//! The layout of kernel object memory and the set of its filled slots.
//!
//! The kernel maps one 4 KiB page per kernel object slot (ADR 0099). The
//! region is split into fixed ranges by object kind: created domain records
//! (ADR 0099), task capability tables (ADR 0100) and shared-buffer records
//! (ADR 0101).

use crate::domains::MAX_DOMAINS;

/// Pages in the kernel object region.
pub const PAGES: usize = 2048;
/// Pages reserved for task capability tables, one per task slot.
pub const TABLE_PAGES: usize = 512;
/// The most shared buffers the kernel keeps at once, one record page each.
pub const MAX_BUFFERS: usize = PAGES - BUFFER_FIRST;

const TABLE_FIRST: usize = MAX_DOMAINS;
const BUFFER_FIRST: usize = TABLE_FIRST + TABLE_PAGES;

const _: () = assert!(BUFFER_FIRST < PAGES && MAX_BUFFERS.is_multiple_of(64));

/// The object page of domain slot `index`.
pub const fn domain_page(index: usize) -> Option<usize> {
    if index < MAX_DOMAINS {
        Some(index)
    } else {
        None
    }
}

/// The object page of task slot `slot`'s capability table.
pub const fn table_page(slot: usize) -> Option<usize> {
    if slot < TABLE_PAGES {
        Some(TABLE_FIRST + slot)
    } else {
        None
    }
}

/// The object page of shared-buffer entry `entry`'s record.
pub const fn buffer_page(entry: usize) -> Option<usize> {
    if entry < MAX_BUFFERS {
        Some(BUFFER_FIRST + entry)
    } else {
        None
    }
}

/// The filled slots of `WORDS * 64` object slots, one bit each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Filled<const WORDS: usize>([u64; WORDS]);

impl<const WORDS: usize> Default for Filled<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const WORDS: usize> Filled<WORDS> {
    /// Slots in the set.
    pub const SLOTS: usize = WORDS * 64;

    pub const fn new() -> Self {
        Self([0; WORDS])
    }

    pub const fn contains(&self, slot: usize) -> bool {
        slot < Self::SLOTS && self.0[slot / 64] & 1 << (slot % 64) != 0
    }

    /// The lowest empty slot.
    pub fn first_empty(&self) -> Option<usize> {
        self.0
            .iter()
            .position(|word| *word != u64::MAX)
            .map(|word| word * 64 + self.0[word].trailing_ones() as usize)
    }

    /// Fill an empty slot. Return false for a filled or out-of-range slot.
    pub fn fill(&mut self, slot: usize) -> bool {
        if slot >= Self::SLOTS || self.contains(slot) {
            return false;
        }
        self.0[slot / 64] |= 1 << (slot % 64);
        true
    }

    /// Empty a filled slot. Return false for an empty or out-of-range slot.
    pub fn empty(&mut self, slot: usize) -> bool {
        if !self.contains(slot) {
            return false;
        }
        self.0[slot / 64] &= !(1 << (slot % 64));
        true
    }

    /// Filled slots.
    pub fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    /// The filled slots in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        (0..Self::SLOTS).filter(|&slot| self.contains(slot))
    }
}
