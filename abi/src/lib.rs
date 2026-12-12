#![no_std]

use core::{ops::Range, slice};

pub mod acpi;
pub mod args;
pub mod authority;
pub mod boot_options;
pub mod buffers;
pub mod clipboard;
pub mod desktop;
pub mod desktop_apps;
pub mod desktop_settings;
pub mod display;
pub mod domains;
mod edit_history;
pub mod elf;
pub mod file_browser;
pub mod framebuffer;
pub mod glyphs;
pub mod ipc;
pub mod keyboard;
pub mod net;
pub mod notes;
pub mod objects;
pub mod package;
pub mod paint;
pub mod pointer;
pub mod ramfs;
pub mod repository;
pub mod scrollback;
pub mod smp;
pub mod storage;
pub mod surface;
pub mod terminal;
pub mod terminal_history;
pub mod text;
pub mod text_editor;
pub mod time;
pub mod trail;
pub mod user;
pub mod vfs;
pub mod widgets;

pub const FRAME_SIZE: u64 = 4096;
/// Returned frames the allocator keeps inline, before the kernel extends the
/// pool with storage for every usable frame (ADR 0102).
pub const RECYCLED_FRAME_CAPACITY: usize = 416;
/// Returned-frame addresses that one 4 KiB storage page holds.
pub const RECYCLED_PER_PAGE: u64 = FRAME_SIZE / size_of::<u64>() as u64;

/// Pages of storage that extend the recycled pool so that it holds every
/// one of `frames` usable frames: one address word per frame beyond the
/// inline part (ADR 0102).
pub const fn recycled_storage_pages(frames: u64) -> u64 {
    frames
        .saturating_sub(RECYCLED_FRAME_CAPACITY as u64)
        .div_ceil(RECYCLED_PER_PAGE)
}
pub const USABLE: u64 = 0;
pub const BOOTLOADER_RECLAIMABLE: u64 = 5;

/// A Limine physical memory descriptor. Only type zero is immediately usable.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

#[derive(Debug, PartialEq)]
pub struct Summary {
    pub entries: usize,
    pub usable_bytes: u64,
}

pub fn summarize(
    regions: impl IntoIterator<Item = Result<Region, &'static str>>,
) -> Result<Summary, &'static str> {
    let mut summary = Summary {
        entries: 0,
        usable_bytes: 0,
    };
    let mut previous_base = 0;
    let mut covered_end = 0;
    let mut exclusive_end = 0;
    for region in regions {
        let r = region?;
        let end = r
            .base
            .checked_add(r.length)
            .ok_or("physical range overflow")?;
        if r.length == 0 {
            return Err("empty descriptor");
        }
        if r.base < previous_base {
            return Err("unordered memory map");
        }
        if matches!(r.kind, USABLE | BOOTLOADER_RECLAIMABLE) {
            if !(r.base | r.length).is_multiple_of(FRAME_SIZE) {
                return Err("unaligned usable or bootloader-reclaimable memory");
            }
            if r.base < covered_end {
                return Err("overlapping usable or bootloader-reclaimable memory");
            }
            exclusive_end = end;
        } else if r.base < exclusive_end {
            return Err("overlapping usable or bootloader-reclaimable memory");
        }
        if r.kind == USABLE {
            summary.usable_bytes += r.length; // Disjoint ranges fit below the checked final end.
        }
        previous_base = r.base;
        covered_end = covered_end.max(end);
        summary.entries += 1;
    }
    if summary.usable_bytes == 0 {
        return Err("no usable memory");
    }
    Ok(summary)
}

#[derive(Debug, PartialEq, Eq)]
pub struct PhysicalFrame(u64);

impl PhysicalFrame {
    pub fn start(&self) -> u64 {
        self.0
    }

    /// Name the frame at `start`, which the caller owns through a page
    /// table entry. The kernel uses it for heap pages and tables, which only
    /// their entries record (ADR 0106).
    ///
    /// # Safety
    /// `start` is the frame-aligned address of a frame the caller owns, and
    /// no other `PhysicalFrame` names it while the returned one lives, or
    /// the returned one is dropped without being released or stored.
    pub unsafe fn from_owned(start: u64) -> Self {
        Self(start)
    }
}

/// Uses returned frames first, then issues untouched usable frames in physical order.
/// The kernel creates a single allocator for its boot memory map.
///
/// Returned frames form one last-in, first-out stack. Its first
/// [`RECYCLED_FRAME_CAPACITY`] positions are inline, and the rest live in
/// storage that the kernel attaches once its own mappings exist, sized for
/// every usable frame (ADR 0102).
pub struct FrameAllocator<'a> {
    remaining: slice::Iter<'a, Region>,
    next: u64,
    end: u64,
    summary: Summary,
    recycled: [Option<PhysicalFrame>; RECYCLED_FRAME_CAPACITY],
    /// Frame addresses at stack positions from `RECYCLED_FRAME_CAPACITY` on.
    spill: &'a mut [u64],
    recycled_count: usize,
}

impl<'a> FrameAllocator<'a> {
    pub fn new(regions: &'a [Region], kernel: Range<u64>) -> Result<Self, &'static str> {
        if kernel.start >= kernel.end || !(kernel.start | kernel.end).is_multiple_of(FRAME_SIZE) {
            return Err("invalid physical kernel range");
        }
        let summary = summarize(regions.iter().copied().map(Ok))?;
        if regions
            .iter()
            .any(|r| r.kind == USABLE && r.base < kernel.end && kernel.start < r.base + r.length)
        {
            return Err("usable memory intersects the physical kernel image");
        }
        Ok(Self {
            remaining: regions.iter(),
            next: 0,
            end: 0,
            summary,
            recycled: [const { None }; RECYCLED_FRAME_CAPACITY],
            spill: &mut [],
            recycled_count: 0,
        })
    }

    /// Extend the recycled pool with `storage`, one address word per stack
    /// position beyond the inline part. Return false, attaching nothing, if
    /// storage is already attached.
    pub fn extend_recycled(&mut self, storage: &'a mut [u64]) -> bool {
        if !self.spill.is_empty() {
            return false;
        }
        self.spill = storage;
        true
    }

    /// The returned frames the pool can hold.
    pub fn recycled_capacity(&self) -> usize {
        RECYCLED_FRAME_CAPACITY + self.spill.len()
    }

    fn take_position(&mut self, position: usize) -> PhysicalFrame {
        match position.checked_sub(RECYCLED_FRAME_CAPACITY) {
            None => self.recycled[position]
                .take()
                .expect("recycled slot filled"),
            Some(spilled) => PhysicalFrame(core::mem::take(&mut self.spill[spilled])),
        }
    }

    fn put_position(&mut self, position: usize, frame: PhysicalFrame) {
        match position.checked_sub(RECYCLED_FRAME_CAPACITY) {
            None => self.recycled[position] = Some(frame),
            Some(spilled) => self.spill[spilled] = frame.0,
        }
    }

    fn position_address(&self, position: usize) -> u64 {
        match position.checked_sub(RECYCLED_FRAME_CAPACITY) {
            None => self.recycled[position]
                .as_ref()
                .map_or(0, PhysicalFrame::start),
            Some(spilled) => self.spill[spilled],
        }
    }

    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    pub fn recycled_frames(&self) -> usize {
        self.recycled_count
    }

    pub fn allocate(&mut self) -> Option<PhysicalFrame> {
        if let Some(frame) = self.allocate_recycled() {
            return Some(frame);
        }
        self.allocate_untouched()
    }

    /// Issue the next untouched usable frame, in physical order, even while
    /// returned frames wait in the recycled pool.
    pub fn allocate_untouched(&mut self) -> Option<PhysicalFrame> {
        if self.next == self.end {
            let region = self.remaining.find(|r| r.kind == USABLE)?;
            self.next = region.base;
            self.end = region.base + region.length;
        }
        let frame = PhysicalFrame(self.next);
        self.next += FRAME_SIZE;
        Some(frame)
    }

    pub fn allocate_recycled(&mut self) -> Option<PhysicalFrame> {
        self.recycled_count = self.recycled_count.checked_sub(1)?;
        Some(self.take_position(self.recycled_count))
    }

    /// Allocate the whole batch or leave the allocator untouched.
    pub fn allocate_batch<const N: usize>(&mut self) -> Option<[PhysicalFrame; N]> {
        self.can_allocate(N)
            .then(|| core::array::from_fn(|_| self.allocate().expect("reserved frame batch")))
    }

    /// Fill every slot with a frame or leave both the slots and allocator untouched.
    pub fn allocate_into(&mut self, slots: &mut [Option<PhysicalFrame>]) -> Option<()> {
        assert!(slots.iter().all(Option::is_none));
        if !self.can_allocate(slots.len()) {
            return None;
        }
        slots.fill_with(|| Some(self.allocate().expect("reserved frame batch")));
        Some(())
    }

    /// Every frame the allocator can still hand out.
    pub fn available_frames(&self) -> u64 {
        self.recycled_count as u64
            + (self.end - self.next) / FRAME_SIZE
            + self
                .remaining
                .as_slice()
                .iter()
                .filter(|region| region.kind == USABLE)
                .map(|region| region.length / FRAME_SIZE)
                .sum::<u64>()
    }

    fn can_allocate(&self, count: usize) -> bool {
        let mut available = self.recycled_count as u64 + (self.end - self.next) / FRAME_SIZE;
        for region in self.remaining.as_slice() {
            if available >= count as u64 {
                break;
            }
            if region.kind == USABLE {
                available += region.length / FRAME_SIZE;
            }
        }
        available >= count as u64
    }

    /// Reissue one previously returned frame while preserving the other frames' order.
    pub fn take_recycled(&mut self, address: u64) -> Option<PhysicalFrame> {
        let index = (0..self.recycled_count)
            .find(|&position| self.position_address(position) == address)?;
        let frame = self.take_position(index);
        for position in index + 1..self.recycled_count {
            let moved = self.take_position(position);
            self.put_position(position - 1, moved);
        }
        self.recycled_count -= 1;
        Some(frame)
    }

    /// Returns the frame to the caller if the recycled pool is full.
    ///
    /// # Safety
    /// The frame must come from this allocator, with its prior mappings,
    /// hardware references and software borrows ended.
    pub unsafe fn release(&mut self, frame: PhysicalFrame) -> Result<(), PhysicalFrame> {
        if self.recycled_count == self.recycled_capacity() {
            return Err(frame);
        }
        self.put_position(self.recycled_count, frame);
        self.recycled_count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn region(base: u64, length: u64) -> Result<Region, &'static str> {
        Ok(Region {
            base,
            length,
            kind: 0,
        })
    }
    #[test]
    fn rejects_invalid_extents() {
        for extent in [region(0, 0), region(1, 4096), region(u64::MAX, 1)] {
            assert!(summarize([extent]).is_err());
        }
        assert!(summarize([region(0, 8192), region(4096, 4096)]).is_err());
    }
}
