//! The layout of kernel object memory and the set of its filled slots.
//!
//! The kernel maps one 4 KiB page per kernel object slot (ADR 0099). The
//! region is split into fixed ranges by object kind: created domain records
//! (ADR 0099), task records (ADR 0103), task capability tables (ADR 0100),
//! shared-buffer records (ADR 0101) and mailbox records (ADR 0104).

use crate::domains::MAX_DOMAINS;

/// Task slots of a program, including headroom for fixed slots (ADR 0140). The fixed
/// slots keep their records in the runtime; every other slot's record has
/// its own page.
pub const MAX_TASKS: usize = 1280;
/// Pages reserved for task capability tables, one per task slot.
pub const TABLE_PAGES: usize = MAX_TASKS;
/// The most shared buffers the kernel keeps at once, one record page each.
pub const MAX_BUFFERS: usize = 512;
/// The most mailboxes the kernel keeps at once, one record page each.
pub const MAX_MAILBOXES: usize = 512;
/// Each buffer and mailbox owns a sparse range of grant leaves.
pub const LEAVES: usize = MAX_TASKS / 64;
pub const GRANT_FIRST: usize = MAILBOX_FIRST + MAX_MAILBOXES;
pub const PAGES: usize = GRANT_FIRST + (MAX_BUFFERS + MAX_MAILBOXES) * LEAVES;
const _: () = assert!(MAX_TASKS.is_multiple_of(64));

pub fn grant_base(record: usize) -> usize {
    assert!((BUFFER_FIRST..GRANT_FIRST).contains(&record));
    GRANT_FIRST + (record - BUFFER_FIRST) * LEAVES
}

const TASK_FIRST: usize = MAX_DOMAINS;
const TABLE_FIRST: usize = TASK_FIRST + MAX_TASKS;
const BUFFER_FIRST: usize = TABLE_FIRST + TABLE_PAGES;
const MAILBOX_FIRST: usize = BUFFER_FIRST + MAX_BUFFERS;

const _: () = assert!(
    PAGES.is_multiple_of(512) && MAX_BUFFERS.is_multiple_of(64) && MAX_MAILBOXES.is_multiple_of(64)
);

/// The object page of domain slot `index`.
pub const fn domain_page(index: usize) -> Option<usize> {
    if index < MAX_DOMAINS {
        Some(index)
    } else {
        None
    }
}

/// The object page of task slot `slot`'s record.
pub const fn task_page(slot: usize) -> Option<usize> {
    if slot < MAX_TASKS {
        Some(TASK_FIRST + slot)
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

/// The object page of mailbox entry `entry`'s record.
pub const fn mailbox_page(entry: usize) -> Option<usize> {
    if entry < MAX_MAILBOXES {
        Some(MAILBOX_FIRST + entry)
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

    /// The empty slots in ascending order.
    pub fn iter_empty(&self) -> impl Iterator<Item = usize> + '_ {
        self.indices(u64::MAX)
    }

    /// The filled slots in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.indices(0)
    }

    fn indices(&self, invert: u64) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(move |(i, word)| {
            let mut bits = *word ^ invert;
            core::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let offset = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(i * 64 + offset)
            })
        })
    }
}
