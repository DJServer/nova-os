//! Scoped ownership of the shared runtime by a caller that can report.
//! Lines written through the guard's scope queue in the HAL and reach COM1
//! after the next ticket is released (ADR 0177, deferred serial output).
use super::{BOOTSTRAP_CPU_SLOT, RuntimeSlot};
use nova_abi::smp::KernelGuard;
use nova_hal::Serial;

/// Several ordinary report lines. An AP leaves the rest to a later
/// release, because its caller may be recalled as soon as the lock is free.
const AP_FLUSH_BYTES: usize = 256;

pub(super) struct Reporting {
    // Taken only by drop.
    guard: Option<KernelGuard<'static, RuntimeSlot>>,
    cpu: usize,
}

impl Reporting {
    pub(super) fn new(guard: KernelGuard<'static, RuntimeSlot>, cpu: usize) -> Self {
        // SAFETY: `guard` is the kernel lock, taken with interrupts masked
        // after this CPU loaded its tables. Drop resumes before release.
        unsafe { nova_hal::defer_output() };
        Self {
            guard: Some(guard),
            cpu,
        }
    }
}

impl core::ops::Deref for Reporting {
    type Target = RuntimeSlot;

    fn deref(&self) -> &RuntimeSlot {
        self.guard.as_ref().expect("guard lives until drop")
    }
}

impl core::ops::DerefMut for Reporting {
    fn deref_mut(&mut self) -> &mut RuntimeSlot {
        self.guard.as_mut().expect("guard lives until drop")
    }
}

impl Drop for Reporting {
    fn drop(&mut self) {
        nova_hal::resume_output();
        drop(self.guard.take());
        // SAFETY: Boot configured COM1, and this CPU is in ring zero with
        // interrupts masked until it leaves the guarded scope.
        let mut serial = unsafe { Serial::use_initialized() };
        if self.cpu == BOOTSTRAP_CPU_SLOT {
            serial.flush();
        } else {
            serial.try_flush(AP_FLUSH_BYTES);
        }
    }
}
