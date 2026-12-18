use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use nova_abi::smp::MAX_CPUS;

// Each CPU is the sole writer of its own baseline. Interrupts stay
// masked from trap entry to local return, including stack switches.
pub(super) static ATTEMPTS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static BASELINE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

pub(crate) fn mark(cpu: usize) {
    BASELINE[cpu].store(ATTEMPTS[cpu].load(Relaxed), Relaxed);
}

pub(crate) fn verify(cpu: usize) {
    assert_eq!(
        BASELINE[cpu].load(Relaxed),
        ATTEMPTS[cpu].load(Relaxed),
        "local dispatch requested RUNTIME on CPU {cpu}"
    );
}
