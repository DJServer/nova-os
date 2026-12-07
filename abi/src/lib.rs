#![no_std]

use core::{ops::Range, slice};

pub mod acpi;
pub mod args;
pub mod buffers;
pub mod desktop;
pub mod display;
pub mod domains;
pub mod elf;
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
pub mod trail;
pub mod user;
pub mod vfs;

pub const FRAME_SIZE: u64 = 4096;
pub const RECYCLED_FRAME_CAPACITY: usize = 416;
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
}

/// Uses returned frames first, then issues untouched usable frames in physical order.
/// The kernel creates a single allocator for its boot memory map.
pub struct FrameAllocator<'a> {
    remaining: slice::Iter<'a, Region>,
    next: u64,
    end: u64,
    summary: Summary,
    recycled: [Option<PhysicalFrame>; RECYCLED_FRAME_CAPACITY],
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
            recycled_count: 0,
        })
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
        self.recycled[self.recycled_count].take()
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
        let frames = &mut self.recycled[..self.recycled_count];
        let index = frames
            .iter()
            .position(|frame| frame.as_ref().is_some_and(|frame| frame.start() == address))?;
        let frame = frames[index].take();
        frames[index..].rotate_left(1);
        self.recycled_count -= 1;
        frame
    }

    /// Returns the frame to the caller if the recycled pool is full.
    ///
    /// # Safety
    /// The frame must come from this allocator, with its prior mappings,
    /// hardware references and software borrows ended.
    pub unsafe fn release(&mut self, frame: PhysicalFrame) -> Result<(), PhysicalFrame> {
        if self.recycled_count == self.recycled.len() {
            return Err(frame);
        }
        self.recycled[self.recycled_count] = Some(frame);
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
