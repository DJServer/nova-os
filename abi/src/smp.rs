//! Task execution ownership, CPU pin tracking, and interprocessor mailboxes.

use core::sync::atomic::{AtomicU16, AtomicU64, Ordering};

const CPU_SLOTS: u16 = 64;
const EDITING: u16 = CPU_SLOTS + 1;
const RETIRED: u16 = CPU_SLOTS + 2;
const PIN_STATE_MASK: u16 = 0xff;
const OWNER_SHIFT: u32 = 8;

/// Execution owner, hardware pins, and the lifetime gate for one task root.
/// The owner survives temporary switches to the bootstrap root. Pins cover
/// the hardware transition and independently exclude edits and retirement.
pub struct Residency {
    // The low byte contains the pin count or lifecycle state. The high byte
    // is zero or the logical execution owner's slot plus one.
    state: AtomicU16,
    cpus: AtomicU64,
}

impl Residency {
    pub const fn new() -> Self {
        Self {
            state: AtomicU16::new(0),
            cpus: AtomicU64::new(0),
        }
    }

    /// Claim the task's single execution context before running it.
    pub fn claim_execution(&self, cpu: usize) -> bool {
        if cpu >= usize::from(CPU_SLOTS) {
            return false;
        }
        let owner = (cpu as u16 + 1) << OWNER_SHIFT;
        self.state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state < EDITING).then_some(state | owner)
            })
            .is_ok()
    }

    /// Publish that the owner has saved or discarded the context and stopped
    /// executing the task. Its hardware pin is released separately.
    pub fn release_execution(&self, cpu: usize) -> bool {
        if cpu >= usize::from(CPU_SLOTS) {
            return false;
        }
        let owner = cpu as u16 + 1;
        self.state
            .try_update(Ordering::Release, Ordering::Relaxed, |state| {
                (state >> OWNER_SHIFT == owner).then_some(state & PIN_STATE_MASK)
            })
            .is_ok()
    }

    pub fn execution_cpu(&self) -> Option<usize> {
        usize::from(self.state.load(Ordering::Acquire) >> OWNER_SHIFT).checked_sub(1)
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
                (state & PIN_STATE_MASK < CPU_SLOTS).then_some(state + 1)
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
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & PIN_STATE_MASK == 0).then_some(state | EDITING)
            })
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
        self.residency
            .state
            .fetch_and(!PIN_STATE_MASK, Ordering::Release);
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
