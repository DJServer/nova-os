//! The owner is the CPU executing the synchronous callback. A failed
//! acquisition cannot construct the guard or run the callback.
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

pub struct Transmitter {
    // A writer may reserve the next turn while a line is being sent.
    // The current writer cannot reacquire ahead of a reserved successor.
    next: AtomicBool,
    active: AtomicBool,
}

impl Transmitter {
    pub const fn new() -> Self {
        Self {
            next: AtomicBool::new(false),
            active: AtomicBool::new(false),
        }
    }

    pub fn try_with<R>(&self, polls: u32, write: impl FnOnce() -> R) -> Option<R> {
        let mut reservation = None;
        for _ in 0..polls {
            if reservation.is_none() {
                reservation = Owner::claim(&self.next);
            }
            if reservation.is_some()
                && let Some(_owner) = Owner::claim(&self.active)
            {
                drop(reservation);
                return Some(write());
            }
            core::hint::spin_loop();
        }
        // Dropping a timed-out reservation only releases the next turn.
        None
    }
}

struct Owner<'a>(&'a AtomicBool);
impl<'a> Owner<'a> {
    fn claim(flag: &'a AtomicBool) -> Option<Self> {
        if !flag.load(Ordering::Relaxed)
            && flag
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        {
            Some(Self(flag))
        } else {
            None
        }
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Whole lines formatted by a lock holder and sent after its release.
/// The kernel lock serializes producers. The active transmitter is the
/// only consumer. Neither side waits for the other.
pub struct Backlog<const N: usize> {
    bytes: [AtomicU8; N],
    // Free-running positions. The producer owns `head` and the consumer
    // owns `tail`. Each release publishes the bytes or the space behind it.
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl<const N: usize> Backlog<N> {
    pub const fn new() -> Self {
        assert!(N.is_power_of_two());
        Self {
            bytes: [const { AtomicU8::new(0) }; N],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.head.load(Ordering::Acquire) == self.tail.load(Ordering::Acquire)
    }

    /// Publish the complete line or nothing. Return false when it does
    /// not fit, so that the caller can send it directly without loss.
    pub fn push(&self, args: core::fmt::Arguments<'_>) -> bool {
        struct Line<'a, const N: usize>(&'a Backlog<N>, usize, usize);
        impl<const N: usize> core::fmt::Write for Line<'_, N> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let used = self.1.wrapping_sub(self.2);
                if s.len() > N - used {
                    return Err(core::fmt::Error);
                }
                for byte in s.bytes() {
                    self.0.bytes[self.1 % N].store(byte, Ordering::Relaxed);
                    self.1 = self.1.wrapping_add(1);
                }
                Ok(())
            }
        }
        let head = self.head.load(Ordering::Relaxed);
        let mut line = Line(self, head, self.tail.load(Ordering::Acquire));
        if core::fmt::write(&mut line, args).is_err() {
            return false;
        }
        self.head.store(line.1, Ordering::Release);
        true
    }

    /// Send at most `limit` of the bytes published before the call, in
    /// order. A failed device loses them, as a failed direct write would.
    /// Only the active transmitter may call this.
    pub fn drain(
        &self,
        limit: usize,
        mut send: impl FnMut(u8) -> core::fmt::Result,
    ) -> core::fmt::Result {
        let head = self.head.load(Ordering::Acquire);
        let mut tail = self.tail.load(Ordering::Relaxed);
        for _ in 0..head.wrapping_sub(tail).min(limit) {
            if let Err(error) = send(self.bytes[tail % N].load(Ordering::Relaxed)) {
                self.tail.store(head, Ordering::Release);
                return Err(error);
            }
            tail = tail.wrapping_add(1);
            self.tail.store(tail, Ordering::Release);
        }
        Ok(())
    }
}

/// Bound diagnostics independently of individual UART readiness polls.
pub fn diagnostic(
    out: &mut impl core::fmt::Write,
    args: core::fmt::Arguments<'_>,
) -> core::fmt::Result {
    struct Limited<'a, W>(&'a mut W, usize);
    impl<W: core::fmt::Write> core::fmt::Write for Limited<'_, W> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let n = s.floor_char_boundary(self.1);
            self.0.write_str(&s[..n])?;
            self.1 -= n;
            if n < s.len() {
                return Err(core::fmt::Error);
            }
            Ok(())
        }
    }
    core::fmt::write(&mut Limited(out, 512), args)
}

#[cfg(test)]
#[test]
fn reserved_successor_prevents_immediate_reacquisition() {
    let tx = Transmitter::new();
    let owner = Owner::claim(&tx.active).unwrap();
    let successor = Owner::claim(&tx.next).unwrap();
    drop(owner);
    assert_eq!(tx.try_with(1, || 1), None);
    assert!(!tx.active.load(Ordering::Relaxed));
    drop(successor);
    assert_eq!(tx.try_with(1, || 2), Some(2));
}
