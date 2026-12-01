#![no_std]
use core::{mem, ptr, slice};
use nova_abi::{Region, Summary, summarize};

core::arch::global_asm!(include_str!("requests.S"));

#[repr(C)]
struct Response {
    revision: u64,
    count: u64,
    entries: *const *const Region,
}

unsafe extern "C" {
    static nova_base_revision: u64;
    static nova_memory_response: *const Response;
}

fn valid<T>(p: *const T, n: usize) -> bool {
    !p.is_null()
        && p.is_aligned()
        && n.checked_mul(mem::size_of::<T>())
            .and_then(|bytes| p.addr().checked_add(bytes))
            .is_some()
}

/// # Safety
/// Requires a trusted Limine handoff. All loader-owned descriptors and the
/// pointer array must remain mapped and immutable throughout this call.
pub unsafe fn memory_summary() -> Result<Summary, &'static str> {
    // SAFETY: The linker retains both aligned slots; the loader finished writing before entry.
    let (revision, response) = unsafe {
        (
            ptr::read_volatile(&raw const nova_base_revision),
            ptr::read_volatile(&raw const nova_memory_response),
        )
    };
    if revision != 0 || !valid(response, 1) {
        return Err("missing Limine handoff");
    }
    // SAFETY: The handoff contract supplies a mapped response at this checked address.
    let response = unsafe { &*response };
    if response.revision != 0 || !(1..=4096).contains(&response.count) {
        return Err("unsupported memory map");
    }
    let count = response.count as usize;
    if !valid(response.entries, count) {
        return Err("invalid descriptor array");
    }
    // SAFETY: The loader owns this immutable array of count pointers, bounded above to 4096.
    let entries = unsafe { slice::from_raw_parts(response.entries, count) };
    summarize(entries.iter().map(|&p| {
        if !valid(p, 1) {
            return Err("invalid descriptor pointer");
        }
        // SAFETY: Limine supplies a mapped initialized descriptor for each checked pointer.
        Ok(unsafe { p.read() })
    }))
}
