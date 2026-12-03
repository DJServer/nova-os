use nova_abi::{Region, framebuffer::Layout};

use crate::valid;

const FRAMEBUFFER_MEMORY: u64 = 7;
const RGB_MEMORY_MODEL: u8 = 1;
const MAX_FRAMEBUFFERS: usize = 16;

#[repr(C)]
struct Response {
    _revision: u64,
    count: u64,
    framebuffers: *const *const Descriptor,
}

#[repr(C)]
struct Descriptor {
    address: u64,
    width: u64,
    height: u64,
    pitch: u64,
    bits_per_pixel: u16,
    memory_model: u8,
    red_size: u8,
    red_shift: u8,
    green_size: u8,
    green_shift: u8,
    blue_size: u8,
    blue_shift: u8,
}

unsafe extern "C" {
    static nova_framebuffer_response: *const Response;
}

#[derive(Clone, Copy)]
pub struct BootFramebuffer {
    pub physical: u64,
    pub layout: Layout,
}

/// # Safety
/// Limine's mappings must be active, with initialized response objects for the
/// reported framebuffer table and descriptors. The memory map and HHDM offset
/// must belong to the same handoff.
pub unsafe fn framebuffer(regions: &[Region], direct_map: u64) -> Option<BootFramebuffer> {
    // SAFETY: Limine initialized the retained slot before entering the BSP.
    let response = unsafe { (&raw const nova_framebuffer_response).read_volatile() };
    if !valid(response, 1) {
        return None;
    }
    // SAFETY: The loader supplied an initialized response prefix.
    let response = unsafe { &*response };
    let count = usize::try_from(response.count).ok()?;
    if !(1..=MAX_FRAMEBUFFERS).contains(&count) || !valid(response.framebuffers, count) {
        return None;
    }
    // SAFETY: Limine supplies the initialized descriptor array of the bounded size.
    let framebuffers = unsafe { core::slice::from_raw_parts(response.framebuffers, count) };
    for &descriptor in framebuffers {
        if !valid(descriptor, 1) {
            continue;
        }
        // SAFETY: Each descriptor has the initialized revision-zero prefix.
        let descriptor = unsafe { &*descriptor };
        if let Some(framebuffer) = descriptor.validate(regions, direct_map) {
            return Some(framebuffer);
        }
    }
    None
}

impl Descriptor {
    fn validate(&self, regions: &[Region], direct_map: u64) -> Option<BootFramebuffer> {
        if self.memory_model != RGB_MEMORY_MODEL
            || self.bits_per_pixel != 32
            || [self.red_size, self.green_size, self.blue_size] != [8; 3]
        {
            return None;
        }
        let layout = Layout::rgb32(
            self.width,
            self.height,
            self.pitch,
            [self.red_shift, self.green_shift, self.blue_shift],
        )?;
        let physical = self.address.checked_sub(direct_map)?;
        let pages = layout.page_range(physical)?;
        let end = physical.checked_add(layout.bytes())?;
        if pages.end > 1 << 52
            || !regions.iter().any(|region| {
                region.kind == FRAMEBUFFER_MEMORY
                    && region.base <= physical
                    && region
                        .base
                        .checked_add(region.length)
                        .is_some_and(|limit| limit >= end)
            })
        {
            return None;
        }
        Some(BootFramebuffer { physical, layout })
    }
}
