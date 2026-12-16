//! Only the benchmark supervisor opens epochs. Writers hold RUNTIME.
//! The BSP closes the epoch under the same lock before emitting rows.
use crate::{cputime, scheduler_storage::accounts};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use nova_hal::Serial;

static START: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(crate) struct Stats {
    samples: AtomicU64,
    wait: AtomicU64,
    select: AtomicU64,
    throttles: AtomicU64,
    deficit: AtomicU64,
    periods: AtomicU64,
}

pub(super) fn begin() {
    for a in accounts() {
        let s = &a.stats;
        for v in [
            &s.samples,
            &s.wait,
            &s.select,
            &s.throttles,
            &s.deficit,
            &s.periods,
        ] {
            v.store(0, Relaxed);
        }
    }
    START.store(cputime::now(), Relaxed);
}

pub(super) fn end() {
    START.store(0, Relaxed);
}

pub(super) fn stamp() -> u64 {
    if START.load(Relaxed) == 0 {
        0
    } else {
        cputime::now()
    }
}

pub(super) fn dequeue(domain: u16, queued: u64, selecting: u64) {
    let start = START.load(Relaxed);
    if start != 0
        && queued >= start
        && let Some(a) = accounts().get(domain as usize)
    {
        let now = cputime::now();
        a.stats.wait.fetch_add(now.saturating_sub(queued), Relaxed);
        a.stats
            .select
            .fetch_add(now.saturating_sub(selecting), Relaxed);
        a.stats.samples.fetch_add(1, Relaxed);
    }
}

pub(super) fn throttle(domain: u16) {
    if START.load(Relaxed) != 0
        && let Some(a) = accounts().get(domain as usize)
    {
        a.stats.throttles.fetch_add(1, Relaxed);
    }
}

pub(crate) fn close_period(a: &crate::scheduler_storage::Account, from: u64) {
    let start = START.load(Relaxed);
    if start != 0 && from >= start {
        let g = a.guarantee.load(Relaxed);
        if g != 0 {
            a.stats
                .deficit
                .fetch_add(g.saturating_sub(a.used.load(Relaxed)), Relaxed);
            a.stats.periods.fetch_add(1, Relaxed);
        }
    }
}

pub(super) fn report(serial: &mut Serial) {
    for (slot, a) in accounts().iter().enumerate() {
        let s = &a.stats;
        let n = s.samples.load(Relaxed);
        let throttles = s.throttles.load(Relaxed);
        if n != 0 || throttles != 0 || s.periods.load(Relaxed) != 0 {
            writeln!(
                serial,
                "DOMAIN {slot} {n} {} {} {throttles} {} {}",
                cputime::as_nanoseconds(s.wait.load(Relaxed)),
                cputime::as_nanoseconds(s.select.load(Relaxed)),
                s.periods.load(Relaxed),
                cputime::as_nanoseconds(s.deficit.load(Relaxed))
            )
            .unwrap();
        }
    }
}
