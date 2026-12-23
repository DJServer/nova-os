use core::{
    mem::offset_of,
    slice,
    sync::atomic::{AtomicU64, Ordering},
};
use nova_abi::{
    BOOTLOADER_RECLAIMABLE, Region,
    acpi::{MAX_PROCESSORS, Processor},
    smp::{CpuMask, choose_cpus},
};

use crate::valid;

#[repr(C)]
pub struct Entry {
    uid: u32,
    apic_id: u32,
    _reserved: u64,
    goto_address: AtomicU64,
    argument: AtomicU64,
}

#[repr(C)]
struct Response {
    _revision: u64,
    _flags: u32,
    bootstrap_id: u32,
    count: u64,
    entries: *const *const Entry,
}

unsafe extern "C" {
    static nova_mp_response: *const Response;
}

#[derive(Clone, Copy)]
pub struct Cpu {
    pub processor: Processor,
    physical: u64,
}

impl Cpu {
    pub fn argument_address(self) -> u64 {
        self.physical + offset_of!(Entry, argument) as u64
    }

    pub fn goto_address(self) -> u64 {
        self.physical + offset_of!(Entry, goto_address) as u64
    }
}

pub struct Handoff {
    pub bootstrap_id: u32,
    /// CPUs that stay out of this boot, by index in `cpus`.
    spare: CpuMask,
    cpus: [Option<Cpu>; MAX_PROCESSORS],
}

impl Handoff {
    pub fn cpus(&self) -> impl Iterator<Item = Cpu> + '_ {
        self.cpus.iter().flatten().copied()
    }

    pub fn secondaries(&self) -> impl Iterator<Item = Cpu> + '_ {
        self.cpus
            .iter()
            .enumerate()
            .filter(|&(index, _)| !self.spare.contains(index))
            .filter_map(|(_, cpu)| *cpu)
            .filter(|cpu| cpu.processor.apic_id != self.bootstrap_id)
    }

    /// The CPUs that [`Self::limit`] left out.
    pub fn spares(&self) -> impl Iterator<Item = Cpu> + '_ {
        self.spare.iter().filter_map(|index| self.cpus[index])
    }

    /// Keep at most `limit` CPUs, on different cores while there are any.
    pub fn limit(&mut self, limit: usize, smt_shift: u32) {
        let mut ids = [0; MAX_PROCESSORS];
        let (mut count, mut bootstrap) = (0, 0);
        for (index, cpu) in self.cpus().enumerate() {
            ids[index] = cpu.processor.apic_id;
            if ids[index] == self.bootstrap_id {
                bootstrap = index;
            }
            count = index + 1;
        }
        let kept = choose_cpus(&ids[..count], bootstrap, smt_shift, limit);
        self.spare = CpuMask::EMPTY;
        for index in (0..count).filter(|&index| !kept.contains(index)) {
            self.spare.insert(index);
        }
    }
}

/// Capture loader-owned MP descriptors without retaining any virtual pointers.
///
/// # Safety
/// The loader root and the trusted, immutable Limine memory map must still be
/// live. The bootloader's MP entries must remain reserved until shutdown.
pub unsafe fn capture(regions: &[Region], direct_map: u64) -> Option<Handoff> {
    // SAFETY: Limine wrote the request slot before handing off the BSP.
    let response = unsafe { (&raw const nova_mp_response).read_volatile() };
    loader_physical(regions, direct_map, response, 1)?;
    // SAFETY: This trusted response is initialized and still loader-mapped.
    let response = unsafe { &*response };
    let count = usize::try_from(response.count).ok()?;
    if !(1..=MAX_PROCESSORS).contains(&count) {
        return None;
    }
    loader_physical(regions, direct_map, response.entries, count)?;
    // SAFETY: Limine supplies this bounded, initialized descriptor array.
    let entries = unsafe { slice::from_raw_parts(response.entries, count) };
    let mut handoff = Handoff {
        bootstrap_id: response.bootstrap_id,
        spare: CpuMask::EMPTY,
        cpus: [None; MAX_PROCESSORS],
    };
    for (index, &entry) in entries.iter().enumerate() {
        let physical = loader_physical(regions, direct_map, entry, 1)?;
        // SAFETY: The checked descriptor is immutable except for its atomic
        // startup fields, which remain clear until the kernel releases the AP.
        let entry = unsafe { &*entry };
        if entry.goto_address.load(Ordering::Relaxed) != 0
            || handoff
                .cpus()
                .any(|cpu| cpu.processor.apic_id == entry.apic_id)
        {
            return None;
        }
        handoff.cpus[index] = Some(Cpu {
            processor: Processor {
                apic_id: entry.apic_id,
                acpi_uid: entry.uid,
            },
            physical,
        });
    }
    let has_bootstrap = handoff
        .cpus()
        .any(|cpu| cpu.processor.apic_id == handoff.bootstrap_id);
    has_bootstrap.then_some(handoff)
}

/// # Safety
/// Limine must have invoked this AP with its live descriptor under the loader root.
pub unsafe fn argument(entry: *const Entry) -> u64 {
    // SAFETY: The AP received its initialized descriptor from Limine.
    unsafe { (*entry).argument.load(Ordering::Acquire) }
}

fn loader_physical<T>(
    regions: &[Region],
    direct_map: u64,
    p: *const T,
    count: usize,
) -> Option<u64> {
    if !valid(p, count) {
        return None;
    }
    let address = (p.addr() as u64).checked_sub(direct_map)?;
    let bytes = (count * size_of::<T>()) as u64;
    let end = address.checked_add(bytes)?;
    regions
        .iter()
        .any(|region| {
            region.kind == BOOTLOADER_RECLAIMABLE
                && region.base <= address
                && region
                    .base
                    .checked_add(region.length)
                    .is_some_and(|limit| end <= limit)
        })
        .then_some(address)
}
