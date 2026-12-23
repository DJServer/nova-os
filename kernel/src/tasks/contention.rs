//! Opt-in runtime hold attribution. No allocation, task names, arguments
//! or addresses. A sample means an AP call was waiting at release. It
//! gives the full hold length, not the exact intersection of two timers.
use crate::cputime;
use core::{
    fmt::Write,
    panic::Location,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
};
use nova_abi::smp::SpinLock;
use nova_hal::Serial;

const KEEP: usize = 8;
type Site = &'static Location<'static>;
type Sample = (u64, Site);

// AP call guards update this gauge, including calls deferred for recall.
// Holders update the bounded sample under RUNTIME. Reporting and reset
// take only this independent lock and never invoke the scheduler.
static WAITING: AtomicUsize = AtomicUsize::new(0);
static LONGEST: SpinLock<[Option<Sample>; KEEP]> = SpinLock::new([None; KEEP]);

/// Holds, total cycles and longest hold of one acquisition site.
type Total = (Site, u64, u64, u64);
const SITES: usize = 64;
// As LONGEST. A full table counts further sites in UNLISTED.
static TOTALS: SpinLock<[Option<Total>; SITES]> = SpinLock::new([None; SITES]);
static UNLISTED: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicU64 = AtomicU64::new(0);

fn total(site: Site, cycles: u64) {
    TOTALS.with(|totals| {
        for row in totals.iter_mut() {
            let (_, holds, sum, longest) = match row {
                Some(row) if core::ptr::eq(row.0, site) => row,
                Some(_) => continue,
                None => row.insert((site, 0, 0, 0)),
            };
            *holds += 1;
            *sum += cycles;
            *longest = cycles.max(*longest);
            return;
        }
        UNLISTED.fetch_add(1, Relaxed);
    });
}

fn name(site: Site) -> &'static str {
    site.file().rsplit('/').next().unwrap_or("unknown")
}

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
        let cycles = cputime::now().saturating_sub(self.0);
        total(self.1, cycles);
        if WAITING.load(Relaxed) == 0 {
            return;
        }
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
    TOTALS.with(|totals| totals.fill(None));
    UNLISTED.store(0, Relaxed);
    STARTED.store(cputime::now(), Relaxed);
}

/// Cumulative hold time per site. Successive snapshots delimit phases of
/// the workload. Read them with `tools/lock_phases.py`. The caller holds
/// neither the kernel lock nor COM1.
pub(super) fn phase(serial: &mut Serial) {
    writeln!(
        serial,
        "Runtime holds: at {} ns, {} unlisted",
        cputime::as_nanoseconds(cputime::now().saturating_sub(STARTED.load(Relaxed))),
        UNLISTED.load(Relaxed)
    )
    .unwrap();
    let totals = TOTALS.with(|totals| *totals);
    for (site, holds, sum, longest) in totals.into_iter().flatten() {
        writeln!(
            serial,
            "Runtime hold: {}:{} {holds} {} {}",
            name(site),
            site.line(),
            cputime::as_nanoseconds(sum),
            cputime::as_nanoseconds(longest)
        )
        .unwrap();
    }
}

pub(super) fn report(serial: &mut Serial) {
    phase(serial);
    let samples = LONGEST.with(|samples| *samples);
    for (duration, site) in samples.into_iter().flatten() {
        writeln!(
            serial,
            "Contended hold: {} ns at {}:{}",
            cputime::as_nanoseconds(duration),
            name(site),
            site.line()
        )
        .unwrap();
    }
}
