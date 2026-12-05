//! Mailbox with one outstanding request, one producer, and one receiver.

use core::sync::atomic::{AtomicU64, Ordering};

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
