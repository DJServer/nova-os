//! The owner is the CPU executing the synchronous callback. A failed
//! acquisition cannot construct the guard or run the callback.
use core::sync::atomic::{AtomicBool, Ordering};

pub struct Transmitter(AtomicBool);

impl Transmitter {
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    pub fn try_with<R>(&self, polls: u32, write: impl FnOnce() -> R) -> Option<R> {
        for _ in 0..polls {
            if self
                .0
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                let _owner = Owner(&self.0);
                return Some(write());
            }
            core::hint::spin_loop();
        }
        None
    }
}

struct Owner<'a>(&'a AtomicBool);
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
