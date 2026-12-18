//! Opt-in runtime hold attribution. No allocation, task names, arguments
//! or addresses. A sample means an AP call was waiting at release. It
//! gives the full hold length, not the exact intersection of two timers.
use crate::cputime;
use core::sync::atomic::AtomicU64;
use core::{
    fmt::Write,
    panic::Location,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use nova_abi::smp::{MAX_CPUS, SpinLock};
use nova_hal::Serial;

const KEEP: usize = 8;
type Site = &'static Location<'static>;
type Sample = (u64, Site);

// AP call guards update this gauge, including calls deferred for recall.
// Holders update the bounded sample under RUNTIME. Reporting and reset
// take only this independent lock and never invoke the scheduler.
static WAITING: AtomicUsize = AtomicUsize::new(0);
static LONGEST: SpinLock<[Option<Sample>; KEEP]> = SpinLock::new([None; KEEP]);

pub(super) struct Waiting;

impl Waiting {
    pub(super) fn begin() -> Self {
        WAITING.fetch_add(1, Relaxed);
        Self
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Relaxed);
    }
}

pub(super) struct Hold(u64, Site);

impl Hold {
    pub(super) fn begin(site: Site) -> Self {
        Self(cputime::now(), site)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if WAITING.load(Relaxed) == 0 {
            return;
        }
        let cycles = cputime::now().saturating_sub(self.0);
        LONGEST.with(|samples| {
            let mut candidate = (cycles, self.1);
            for sample in samples {
                if sample.is_none_or(|s| s.0 < candidate.0) {
                    let Some(old) = sample.replace(candidate) else {
                        break;
                    };
                    candidate = old;
                }
            }
        });
    }
}

pub(super) fn reset() {
    LONGEST.with(|samples| samples.fill(None));
}

pub(super) fn report(serial: &mut Serial) {
    let samples = LONGEST.with(|samples| *samples);
    for (duration, site) in samples.into_iter().flatten() {
        let file = site.file().rsplit('/').next().unwrap_or("unknown");
        writeln!(
            serial,
            "Contended hold: {} ns at {file}:{}",
            cputime::as_nanoseconds(duration),
            site.line()
        )
        .unwrap();
    }
}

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
