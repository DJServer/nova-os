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

use nova_abi::objects::{Filled, Layout, MAX_TASKS};

type Block = Filled<8>;
pub(super) const RECORD_BYTES: usize = 4096 - size_of::<Block>();
const GROUPS: usize = MAX_TASKS.div_ceil(Block::SLOTS);
const NONE: usize = 0;

/// A live group keeps its occupancy word array in the last cache line
/// of one of its charged record pages. Empty groups have no backing.
/// The runtime lock covers anchor changes and the lifetime of iterators.
pub(super) struct Index {
    anchors: [usize; GROUPS],
    page: fn(usize) -> usize,
    capacity: fn(Layout) -> usize,
}

impl Index {
    pub(super) const fn new(page: fn(usize) -> usize, capacity: fn(Layout) -> usize) -> Self {
        Self {
            anchors: [NONE; GROUPS],
            page,
            capacity,
        }
    }

    fn limit(&self) -> usize {
        (self.capacity)(paging::object_layout())
    }

    fn address(&self, slot: usize) -> usize {
        let page = (self.page)(slot);
        let start = paging::object_address(page) as usize;
        start + RECORD_BYTES
    }

    fn block(&self, group: usize) -> Option<&Block> {
        let anchor = self.anchors[group];
        if anchor == NONE {
            return None;
        }
        // SAFETY: fill published an initialized tail. empty transfers it
        // before the record can be unmapped. The record excludes the tail.
        Some(unsafe { &*core::ptr::with_exposed_provenance::<Block>(anchor) })
    }

    pub(super) fn contains(&self, slot: usize) -> bool {
        slot < MAX_TASKS
            && self
                .block(slot / Block::SLOTS)
                .is_some_and(|b| b.contains(slot % Block::SLOTS))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.anchors.iter().all(|&a| a == NONE)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.anchors
            .iter()
            .enumerate()
            .filter_map(|(g, _)| self.block(g).map(|b| (g, b)))
            .flat_map(|(g, b)| b.iter().map(move |i| g * Block::SLOTS + i))
    }

    pub(super) fn first_empty(&self, first: usize) -> Option<usize> {
        let end = self.limit();
        (first / Block::SLOTS..end.div_ceil(Block::SLOTS)).find_map(|g| {
            let base = g * Block::SLOTS;
            let skip = first.saturating_sub(base);
            let offset = match self.block(g) {
                None => skip,
                Some(b) if skip == 0 => b.first_empty()?,
                Some(b) => b.iter_empty().find(|&i| i >= skip)?,
            };
            (base + offset < end).then_some(base + offset)
        })
    }

    /// Copy just one group when the caller may remove records during a scan.
    pub(super) fn group(&self, g: usize) -> impl Iterator<Item = usize> + use<> {
        let mut bits = self.block(g).copied().unwrap_or_default();
        core::iter::from_fn(move || {
            let i = bits.iter().next()?;
            bits.empty(i);
            Some(g * Block::SLOTS + i)
        })
    }

    pub(super) fn groups(&self) -> core::ops::Range<usize> {
        0..self.limit().div_ceil(Block::SLOTS)
    }

    /// # Safety
    /// The runtime owns this mapped slot and reserves its last cache line
    /// for this index until empty. All records use the same page function.
    pub(super) unsafe fn fill(&mut self, slot: usize) -> bool {
        if slot >= self.limit() {
            return false;
        }
        let group = slot / Block::SLOTS;
        let mut block = self.block(group).copied().unwrap_or_default();
        if !block.fill(slot % Block::SLOTS) {
            return false;
        }
        if self.anchors[group] == NONE {
            self.anchors[group] = self.address(slot);
        }
        // SAFETY: The caller supplies the first live page or an existing
        // anchor owns the tail. No borrow of the old block remains.
        unsafe {
            core::ptr::with_exposed_provenance_mut::<Block>(self.anchors[group]).write(block)
        };
        true
    }

    pub(super) fn empty(&mut self, slot: usize) -> bool {
        if !self.contains(slot) {
            return false;
        }
        let group = slot / Block::SLOTS;
        let mut block = *self.block(group).expect("occupied group");
        block.empty(slot % Block::SLOTS);
        if self.anchors[group] == self.address(slot) {
            let Some(next) = block.iter().next() else {
                self.anchors[group] = NONE;
                return true;
            };
            self.anchors[group] = self.address(group * Block::SLOTS + next);
        }
        // SAFETY: The chosen anchor remains live, with its exclusive tail
        // reserved by fill. Only the removed page may be unmapped next.
        unsafe {
            core::ptr::with_exposed_provenance_mut::<Block>(self.anchors[group]).write(block)
        };
        true
    }
}
