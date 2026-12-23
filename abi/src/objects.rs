//! Runtime geometry of the shared kernel object region (ADR 0153).
//! Each unit preserves the M145 proportions. A 32 MiB unit contributes
//! 320 task/capability pairs, 256 domains and 128 records of each IPC kind.
const MIN_UNITS: usize = 4;
const MAX_UNITS: usize = 12;
pub const MAX_TASKS: usize = MAX_UNITS * 320;
pub const MAX_DOMAINS: usize = MAX_UNITS * 256;
pub const MAX_BUFFERS: usize = MAX_UNITS * 128;
pub const MAX_MAILBOXES: usize = MAX_BUFFERS;
pub const LEAVES: usize = MAX_TASKS / 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout(usize);

impl Layout {
    pub fn for_frames(frames: u64) -> Self {
        Self(
            frames
                .div_ceil(8192)
                .clamp(MIN_UNITS as u64, MAX_UNITS as u64) as usize,
        )
    }

    /// The value [`Self::from_units`] restores, never zero.
    pub const fn units(self) -> u64 {
        self.0 as u64
    }

    /// The layout with this many units, as [`Self::units`] returned them.
    ///
    /// # Panics
    /// If `units` is zero, which no layout has.
    #[inline]
    pub const fn from_units(units: u64) -> Self {
        assert!(units != 0, "object layout not published");
        Self(units as usize)
    }

    pub const fn tasks(self) -> usize {
        self.0 * 320
    }
    pub const fn domains(self) -> usize {
        self.0 * 256
    }
    pub const fn buffers(self) -> usize {
        self.0 * 128
    }
    pub const fn mailboxes(self) -> usize {
        self.buffers()
    }
    pub const fn leaves(self) -> usize {
        self.tasks() / 64
    }
    pub const fn grant_first(self) -> usize {
        self.domains() + 2 * self.tasks() + self.buffers() + self.mailboxes()
    }
    pub const fn pages(self) -> usize {
        self.grant_first() + (self.buffers() + self.mailboxes()) * self.leaves()
    }
    pub const fn tables(self) -> usize {
        self.pages().div_ceil(512)
    }
    pub fn domain_page(self, i: usize) -> Option<usize> {
        (i < self.domains()).then_some(i)
    }
    pub fn task_page(self, i: usize) -> Option<usize> {
        (i < self.tasks()).then(|| self.domains() + i)
    }
    pub fn table_page(self, i: usize) -> Option<usize> {
        (i < self.tasks()).then(|| self.domains() + self.tasks() + i)
    }
    pub fn buffer_page(self, i: usize) -> Option<usize> {
        (i < self.buffers()).then(|| self.domains() + 2 * self.tasks() + i)
    }
    pub fn mailbox_page(self, i: usize) -> Option<usize> {
        (i < self.mailboxes()).then(|| self.grant_first() - self.mailboxes() + i)
    }
    pub fn grant_base(self, record: usize) -> usize {
        let first = self.domains() + 2 * self.tasks();
        assert!((first..self.grant_first()).contains(&record));
        self.grant_first() + (record - first) * self.leaves()
    }
}
// The first three slots of the frame-window leaf are in use elsewhere.
const _: () = assert!(Layout(MAX_UNITS).tables() + 3 <= 512);
const _: () = assert!(MAX_TASKS < u16::MAX as usize);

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
