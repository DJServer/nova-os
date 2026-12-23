//! Kernel object page mappings and AP invalidation generation.
use super::*;

/// The address of object page `index`.
pub fn object_address(index: usize) -> u64 {
    assert!(index < object_layout().pages(), "object slot out of range");
    OBJECT_REGION_ADDRESS + index as u64 * FRAME_SIZE
}

/// The address of the page that holds task slot `slot`'s record. The layout
/// places it inside the region, so the check of the slot is enough.
pub fn task_record_address(slot: usize) -> u64 {
    let page = object_layout()
        .task_page(slot)
        .expect("a task slot has an object page");
    OBJECT_REGION_ADDRESS + page as u64 * FRAME_SIZE
}

fn object_entry(index: usize) -> *mut u64 {
    assert!(index < object_layout().pages(), "object slot out of range");
    let tables = ptr::with_exposed_provenance_mut::<u64>(OBJECT_TABLES_ADDRESS as usize);
    tables.wrapping_add(index)
}

/// Object pages unmapped so far. A CPU that takes the kernel lock and saw
/// an older count flushes its translations before it touches an object page
/// (ADR 0119).
static OBJECT_UNMAPS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The object pages unmapped so far, read under the kernel lock.
pub fn object_unmaps() -> u64 {
    OBJECT_UNMAPS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Whether object page `index` is mapped.
pub fn object_mapped(index: usize) -> bool {
    // SAFETY: The kernel half maps the object leaf tables in every root, and
    // only the holder of the kernel lock changes their aligned entries.
    unsafe { object_entry(index).read_volatile() & PRESENT != 0 }
}

/// Map the frame at `physical` as object page `index`.
///
/// # Safety
/// Run under the kernel lock with interrupts masked, on any CPU. The page
/// must be unmapped and the caller must own the frame, which stays
/// allocated until [`unmap_object`] returns it. No translation of an
/// unmapped entry is cached, and every CPU dropped those of its earlier
/// mapping when it took the lock, so no flush is needed.
pub unsafe fn map_object(index: usize, physical: u64) {
    assert!(!object_mapped(index), "object page already mapped");
    assert_eq!(physical & !ADDRESS_MASK, 0, "unaligned object frame");
    // SAFETY: The lock holder owns the object entries; see the contract.
    unsafe { object_entry(index).write_volatile(physical | PRESENT | WRITE | NO_EXECUTE) };
}

/// Unmap object page `index` and return its frame's address.
///
/// # Safety
/// Run under the kernel lock with interrupts masked, on any CPU, with no
/// reference into the page left. This CPU's flush removes its own
/// translation. Another CPU may still cache one, but it touches object
/// pages only under the lock, and it flushes when it takes the lock and
/// finds that the unmap count moved (ADR 0119).
pub unsafe fn unmap_object(index: usize) -> u64 {
    assert!(object_mapped(index), "object page not mapped");
    let entry = object_entry(index);
    // SAFETY: The lock holder owns the object entries; see the contract.
    let physical = unsafe {
        let physical = entry.read_volatile() & ADDRESS_MASK;
        entry.write_volatile(0);
        x86::invalidate_page(object_address(index));
        physical
    };
    // The lock's release publishes the count with the cleared entry.
    OBJECT_UNMAPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    physical
}

/// The unmap count that each AP's cached object translations reflect. Only
/// that AP writes its entry, with interrupts masked. No count matches the
/// initial value, so its first use flushes.
static AP_VIEWS: [core::sync::atomic::AtomicU64; nova_abi::smp::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(u64::MAX) }; nova_abi::smp::MAX_CPUS];

/// Drop AP `cpu`'s stale object translations before it reads a record. An
/// equal count proves that no object page was unmapped since its last
/// flush, so everything it cached since then is still mapped (ADR 0119).
///
/// # Safety
/// The caller runs on AP `cpu` in ring zero with interrupts masked. It holds
/// the lock that covers every record it reads next. `root` is active.
pub unsafe fn refresh_objects(cpu: usize, root: u64) {
    use core::sync::atomic::Ordering;
    // Read the count before the flush. An unmap that races with it under
    // another lock changes the count again and forces the next flush.
    let count = object_unmaps();
    if AP_VIEWS[cpu].load(Ordering::Relaxed) != count {
        // SAFETY: Reloading the active root keeps every mapping. PCID and
        // global pages are off, so it drops every cached translation.
        unsafe { nova_hal::x86::switch_root(root) };
        AP_VIEWS[cpu].store(count, Ordering::Relaxed);
    }
}
