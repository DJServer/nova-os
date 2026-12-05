//! CPU pin tracking and single-request interprocessor mailboxes.

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

const CPU_SLOTS: u8 = 64;
const EDITING: u8 = CPU_SLOTS + 1;
const RETIRED: u8 = CPU_SLOTS + 2;

/// Active CPU pins and the exclusive edit and retirement gate for one root.
/// A pin covers the entire hardware transition, not just the active CR3.
pub struct Residency {
    state: AtomicU8,
    cpus: AtomicU64,
}

impl Residency {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            cpus: AtomicU64::new(0),
        }
    }

    /// Reserve the root before the CPU loads it.
    pub fn pin(&self, cpu: usize) -> bool {
        if cpu >= usize::from(CPU_SLOTS) {
            return false;
        }
        let bit = 1_u64 << cpu;
        // The count refutes quiescence even while the per-CPU bit is being added.
        if self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state < CPU_SLOTS).then_some(state + 1)
            })
            .is_err()
        {
            return false;
        }
        if self.cpus.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            self.state.fetch_sub(1, Ordering::Release);
            return false;
        }
        true
    }

    /// End the reservation after the CPU has switched away and flushed its
    /// translations, or after an entry that never loaded the root.
    pub fn unpin(&self, cpu: usize) -> bool {
        if cpu >= usize::from(CPU_SLOTS) {
            return false;
        }
        let bit = 1_u64 << cpu;
        if self.cpus.fetch_and(!bit, Ordering::AcqRel) & bit == 0 {
            return false;
        }
        self.state.fetch_sub(1, Ordering::Release);
        true
    }

    /// Snapshot of published CPU bits. Only the exclusive gate authorizes edits
    /// or reclamation, including when a pin is still being published.
    pub fn cpus(&self) -> u64 {
        self.cpus.load(Ordering::Acquire)
    }

    pub fn edit(&self) -> Option<Edit<'_>> {
        self.state
            .compare_exchange(0, EDITING, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Edit { residency: self })
    }

    pub fn retire(&self) -> bool {
        self.state
            .compare_exchange(0, RETIRED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn is_retired(&self) -> bool {
        self.state.load(Ordering::Acquire) == RETIRED
    }
}

impl Default for Residency {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Edit<'a> {
    residency: &'a Residency,
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        self.residency.state.store(0, Ordering::Release);
    }
}

pub struct Mailbox {
    request: AtomicU64,
    issued: AtomicU64,
    answer: AtomicU64,
    completed: AtomicU64,
}

impl Mailbox {
    pub const fn new() -> Self {
        Self {
            request: AtomicU64::new(0),
            issued: AtomicU64::new(0),
            answer: AtomicU64::new(0),
            completed: AtomicU64::new(0),
        }
    }

    /// Called by the owner of the send side. A pending request is immutable.
    pub fn submit(&self, request: u64) -> Option<u64> {
        let issued = self.issued.load(Ordering::Relaxed);
        if self.completed.load(Ordering::Acquire) != issued {
            return None;
        }
        let next = issued.checked_add(1)?;
        self.request.store(request, Ordering::Relaxed);
        self.issued.store(next, Ordering::Release);
        Some(next)
    }

    /// Called by the receiver. Returns the current generation and its payload.
    pub fn pending(&self) -> Option<(u64, u64)> {
        let issued = self.issued.load(Ordering::Acquire);
        if self.completed.load(Ordering::Relaxed) == issued {
            return None;
        }
        Some((issued, self.request.load(Ordering::Relaxed)))
    }

    /// Called by the receiver after the requested operation has completed.
    pub fn complete(&self, generation: u64, answer: u64) -> bool {
        if generation == 0
            || self.issued.load(Ordering::Relaxed) != generation
            || self.completed.load(Ordering::Relaxed) == generation
        {
            return false;
        }
        self.answer.store(answer, Ordering::Relaxed);
        self.completed.store(generation, Ordering::Release);
        true
    }

    /// The sender reads its answer before submitting a new request.
    pub fn response(&self, generation: u64) -> Option<u64> {
        if generation == 0 || self.completed.load(Ordering::Acquire) != generation {
            return None;
        }
        Some(self.answer.load(Ordering::Relaxed))
    }
}

impl Default for Mailbox {
    fn default() -> Self {
        Self::new()
    }
}
