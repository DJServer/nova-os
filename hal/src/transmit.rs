//! The owner is the CPU executing the synchronous callback. A failed
//! acquisition cannot construct the guard or run the callback.
use core::sync::atomic::{AtomicBool, Ordering};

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
