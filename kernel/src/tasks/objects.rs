//! Pages of kernel object memory for the running program's objects: created
//! domain records, capability tables and shared-buffer records (ADR 0099,
//! ADR 0100, ADR 0101). Each object owns the frame behind its page. The
//! holder of the kernel lock maps and unmaps the pages with the rest of the
//! runtime, with interrupts masked: the BSP in task gates, or an AP that
//! serves a lent task's call (ADR 0119).

use nova_abi::PhysicalFrame;

use super::Programs;
use crate::paging;

/// Allocate a zeroed frame and map it as object page `page`, which must be
/// unmapped. Return the frame, which the caller keeps until [`unmap`], and
/// how many recycled frames it reused.
pub(super) fn map(programs: &mut Programs, page: usize) -> Result<(PhysicalFrame, usize), u64> {
    let recycled = programs.allocator.recycled_frames();
    let mut frames = [None];
    paging::allocate_zeroed(&mut programs.allocator, &mut programs.window, &mut frames)?;
    let frame = frames[0].take().expect("an allocated frame");
    // SAFETY: The lock holder owns the unmapped page and the new frame,
    // which the caller keeps until `unmap` takes it back.
    unsafe { paging::map_object(page, frame.start()) };
    Ok((frame, recycled - programs.allocator.recycled_frames()))
}

/// Unmap object page `page` and return `frame`, which backs it, scrubbed.
///
/// # Safety
/// No reference into the page may remain, and nothing may read the page
/// again until it is mapped anew.
pub(super) unsafe fn unmap(programs: &mut Programs, page: usize, frame: PhysicalFrame) {
    // SAFETY: The caller left no reference into the page, and the frame is
    // released only after the entry is cleared and flushed.
    let physical = unsafe { paging::unmap_object(page) };
    assert_eq!(physical, frame.start(), "an object page moved");
    let mut frames = [Some(frame)];
    // SAFETY: The frame was mapped only as this object page, now unmapped.
    unsafe { paging::release_scrubbed(&mut programs.allocator, &mut programs.window, &mut frames) };
}
