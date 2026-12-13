//! Opt-in benchmark histograms. The BSP opens and closes each epoch.
//! No addresses, arguments, names or tenant data enter these counters.
use core::{
    fmt::Write,
    sync::atomic::{
        AtomicU64,
        Ordering::{Relaxed, SeqCst},
    },
};

#[path = "histogram.rs"]
mod histogram;
use histogram::{BINS, bucket, upper};
const NAMES: [&str; 8] = [
    "wait", "hold", "select", "admit", "storage", "poll", "orphan", "ap_wait",
];
pub const WAIT: usize = 0;
pub const HOLD: usize = 1;
pub const SELECT: usize = 2;
pub const ADMIT: usize = 3;
pub const STORAGE: usize = 4;
pub const POLL: usize = 5;
pub const ORPHAN: usize = 6;
pub const AP_WAIT: usize = 7;
struct Histogram {
    buckets: [AtomicU64; BINS],
    max: AtomicU64,
}
static DATA: [Histogram; NAMES.len()] = [const {
    Histogram {
        buckets: [const { AtomicU64::new(0) }; BINS],
        max: AtomicU64::new(0),
    }
}; NAMES.len()];
static EPOCH: AtomicU64 = AtomicU64::new(0);
static WRITING: AtomicU64 = AtomicU64::new(0);

const _: () = assert!(core::mem::size_of_val(&DATA) + 16 == 16464);
pub fn start() -> bool {
    if !crate::x86::tsc::available() || EPOCH.load(SeqCst) & 1 != 0 {
        return false;
    }
    for h in &DATA {
        for b in &h.buckets {
            b.store(0, Relaxed);
        }
        h.max.store(0, Relaxed);
    }
    EPOCH.fetch_add(1, SeqCst);
    true
}

fn read() -> u64 {
    // SAFETY: Only the ring-zero benchmark runs timers, after start verified
    // TSC support on the homogeneous QEMU machine.
    unsafe { crate::x86::tsc::read() }
}

pub struct Timer {
    epoch: u64,
    start: u64,
    kind: usize,
}
impl Timer {
    pub fn new(kind: usize) -> Self {
        let epoch = EPOCH.load(Relaxed);
        Self {
            epoch,
            start: if epoch & 1 == 1 { read() } else { 0 },
            kind,
        }
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        if self.start == 0 {
            return;
        }
        let cycles = read().saturating_sub(self.start);
        WRITING.fetch_add(1, SeqCst);
        if EPOCH.load(SeqCst) == self.epoch {
            let h = &DATA[self.kind];
            h.buckets[bucket(cycles)].fetch_add(1, Relaxed);
            h.max.fetch_max(cycles, Relaxed);
        }
        WRITING.fetch_sub(1, SeqCst);
    }
}

pub fn finish(serial: &mut crate::Serial, hz: u64) -> core::fmt::Result {
    if EPOCH.load(SeqCst) & 1 == 0 || hz == 0 {
        return Err(core::fmt::Error);
    }
    EPOCH.fetch_add(1, SeqCst);
    while WRITING.load(SeqCst) != 0 {
        core::hint::spin_loop();
    }
    writeln!(
        serial,
        "PROFILE hz={hz} bytes={}",
        core::mem::size_of_val(&DATA) + 16
    )?;
    for (name, h) in NAMES.iter().zip(&DATA) {
        let count = h.buckets.iter().map(|b| b.load(Relaxed)).sum::<u64>();
        if count == 0 {
            continue;
        }
        let ns = |cycles: u64| u128::from(cycles) * 1_000_000_000 / u128::from(hz);
        let max = h.max.load(Relaxed);
        let percentile = |p: u64| {
            let rank = (count * p).div_ceil(100);
            let mut sum = 0;
            for (i, b) in h.buckets.iter().enumerate() {
                sum += b.load(Relaxed);
                if sum >= rank {
                    return ns(upper(i).min(max));
                }
            }
            ns(max)
        };
        writeln!(
            serial,
            "METRIC {name} {count} {} {} {} {}",
            percentile(50),
            percentile(95),
            percentile(99),
            ns(max)
        )?;
    }
    Ok(())
}
