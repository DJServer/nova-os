#![no_std]
use core::{mem, ops::Range, ptr, slice};
use nova_abi::Region;

core::arch::global_asm!(include_str!("requests.S"));

pub const MAX_MEMORY_ENTRIES: usize = 4096;

#[repr(C)]
struct MemoryResponse {
    _revision: u64,
    count: u64,
    entries: *const *const Region,
}

#[repr(C)]
struct ExecutableAddressResponse {
    _revision: u64,
    physical_base: u64,
    virtual_base: u64,
}

#[repr(C)]
struct HhdmResponse {
    _revision: u64,
    offset: u64,
}

unsafe extern "C" {
    static nova_base_revision: u64;
    static nova_memory_response: *const MemoryResponse;
    static nova_executable_address_response: *const ExecutableAddressResponse;
    static nova_hhdm_response: *const HhdmResponse;
    static __nova_kernel_start: u8;
    static __nova_kernel_end: u8;
}

fn valid<T>(p: *const T, n: usize) -> bool {
    !p.is_null()
        && p.is_aligned()
        && n.checked_mul(mem::size_of::<T>()).is_some_and(|bytes| {
            bytes <= isize::MAX as usize && p.addr().checked_add(bytes).is_some()
        })
}

pub struct BootInfo<'a> {
    pub regions: &'a [Region],
    pub kernel: Range<u64>,
    pub direct_map_offset: u64,
}

/// # Safety
/// The trusted Limine handoff must supply mapped, initialized, immutable
/// response objects and, for the full claimed count, a pointer array and descriptors.
pub unsafe fn boot_info(storage: &mut [Region]) -> Result<BootInfo<'_>, &'static str> {
    // SAFETY: The linker retains the aligned slots; Limine finished writing them before entry.
    let (revision, memory, address, hhdm) = unsafe {
        (
            ptr::read_volatile(&raw const nova_base_revision),
            ptr::read_volatile(&raw const nova_memory_response),
            ptr::read_volatile(&raw const nova_executable_address_response),
            ptr::read_volatile(&raw const nova_hhdm_response),
        )
    };
    if revision != 0 || !valid(memory, 1) || !valid(address, 1) || !valid(hhdm, 1) {
        return Err("missing Limine handoff");
    }
    // SAFETY: The trusted handoff supplies the mapped, initialized response prefixes.
    // Newer feature responses preserve the revision-zero fields used here.
    let (memory, address, hhdm) = unsafe { (&*memory, &*address, &*hhdm) };
    let count = usize::try_from(memory.count).map_err(|_| "unsupported memory map")?;
    if !(1..=storage.len().min(MAX_MEMORY_ENTRIES)).contains(&count) {
        return Err("unsupported memory map");
    }
    if !valid(memory.entries, count) {
        return Err("invalid descriptor array");
    }
    // SAFETY: The handoff supplies an immutable array of count pointers, bounded above to 4096.
    let entries = unsafe { slice::from_raw_parts(memory.entries, count) };
    let regions = &mut storage[..count];
    for (region, &p) in regions.iter_mut().zip(entries) {
        if !valid(p, 1) {
            return Err("invalid descriptor pointer");
        }
        // SAFETY: Limine supplies a mapped initialized descriptor for each checked pointer.
        *region = unsafe { p.read() };
    }

    let start = (&raw const __nova_kernel_start).addr() as u64;
    let end = (&raw const __nova_kernel_end).addr() as u64;
    if address.virtual_base != start {
        return Err("Limine executable base differs from the linked kernel base");
    }
    let length = end
        .checked_sub(start)
        .ok_or("invalid linked kernel range")?;
    let physical_end = address
        .physical_base
        .checked_add(length)
        .ok_or("physical kernel range overflow")?;
    Ok(BootInfo {
        regions,
        kernel: address.physical_base..physical_end,
        direct_map_offset: hhdm.offset,
    })
}
