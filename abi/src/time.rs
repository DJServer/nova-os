//! Time-stamp counter arithmetic for CPU time accounting (ADR 0121). The
//! kernel counts CPU time in TSC cycles and converts it to nanoseconds with
//! the frequency it calibrated against the PIT at startup.

/// Local placement class of a complete non-root CPU path. Each entry
/// supplies the guarantee, limit (cycles) and sibling weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPolicy {
    Shared,
    Ordinary,
    Weighted,
}

impl LocalPolicy {
    pub fn classify(path: impl Iterator<Item = (u64, u64, u64)>) -> Self {
        let mut result = Self::Shared;
        for (guarantee, limit, weight) in path {
            if guarantee != 0 || limit != u64::MAX {
                return Self::Shared;
            }
            if weight != crate::domains::DEFAULT_CPU_WEIGHT {
                result = Self::Weighted;
            } else if result == Self::Shared {
                result = Self::Ordinary;
            }
        }
        result
    }

    pub fn admit(self, yielded: bool) -> bool {
        self == Self::Ordinary || (self == Self::Weighted && yielded)
    }
}

#[test]
fn only_voluntary_returns_admit_weighted_paths_and_no_reservation_can_be_bypassed() {
    let ordinary = (0, u64::MAX, crate::domains::DEFAULT_CPU_WEIGHT);
    let weighted = (0, u64::MAX, 300);
    assert_eq!(
        LocalPolicy::classify(core::iter::empty()),
        LocalPolicy::Shared
    );
    assert!(LocalPolicy::classify([ordinary; 2].into_iter()).admit(false));
    for path in [[ordinary, weighted], [weighted, ordinary]] {
        let policy = LocalPolicy::classify(path.into_iter());
        assert!(!policy.admit(false));
        assert!(policy.admit(true));
    }
    for reserved in [(1, u64::MAX, 100), (0, 1000, 300)] {
        for path in [[weighted, reserved], [reserved, ordinary]] {
            assert!(!LocalPolicy::classify(path.into_iter()).admit(true));
        }
    }
}

/// The CPU scheduling period: domains' CPU guarantees and limits are
/// microseconds of CPU time per period (ADR 0122).
pub const CPU_PERIOD_US: u64 = 100_000;
/// The CPU time per period guaranteed to the system domain, which holds
/// the supervisor: a tenth of one CPU (ADR 0122).
pub const SYSTEM_CPU_US: u64 = CPU_PERIOD_US / 10;

/// The PIT's input clock in Hz.
pub const PIT_HZ: u64 = 1_193_182;

/// The PIT counts the kernel waits for while it calibrates the TSC: about
/// 10 ms, short enough for startup and long enough that a count of jitter
/// stays below 0.01%.
pub const CALIBRATION_COUNTS: u16 = 11_932;

/// The TSC frequency in Hz from `cycles` counted over `counts` PIT input
/// clocks. None if either is zero or the frequency overflows.
pub fn calibrated_hz(cycles: u64, counts: u64) -> Option<u64> {
    if cycles == 0 || counts == 0 {
        return None;
    }
    u64::try_from(u128::from(cycles) * u128::from(PIT_HZ) / u128::from(counts))
        .ok()
        .filter(|&hz| hz != 0)
}

/// The TSC frequency to use on a physical machine: the measured one unless
/// CPUID reports another that differs by more than 2%. Firmware can stop the
/// PIT clock, and its output then reads as finished at any time.
pub fn trusted_hz(measured: Option<u64>, reported: Option<u64>) -> Option<u64> {
    match (measured, reported) {
        (Some(measured), Some(reported)) if measured.abs_diff(reported) > reported / 50 => {
            Some(reported)
        }
        (measured, reported) => measured.or(reported),
    }
}

/// The TSC frequency from CPUID leaf 0x15 (denominator, numerator, crystal
/// Hz), or the base MHz of leaf 0x16 where the crystal is not enumerated.
pub fn cpuid_hz(ratio: (u32, u32, u32), base_mhz: u32) -> Option<u64> {
    let (denominator, numerator, crystal) = ratio;
    let hz = if denominator != 0 && numerator != 0 && crystal != 0 {
        u64::from(crystal) * u64::from(numerator) / u64::from(denominator)
    } else {
        u64::from(base_mhz) * 1_000_000
    };
    (hz != 0).then_some(hz)
}

/// `cycles` at `hz` in nanoseconds, rounded down and saturated. Zero when
/// the frequency is unknown.
pub fn nanoseconds(cycles: u64, hz: u64) -> u64 {
    if hz == 0 {
        return 0;
    }
    u64::try_from(u128::from(cycles) * 1_000_000_000 / u128::from(hz)).unwrap_or(u64::MAX)
}

/// The nanoseconds that `counts` PIT input clocks last.
pub fn pit_nanoseconds(counts: u64) -> u64 {
    nanoseconds(counts, PIT_HZ)
}

use core::sync::atomic::{AtomicBool, Ordering::SeqCst};

#[repr(align(64))]
struct Flag(AtomicBool);

impl Flag {
    const fn new() -> Self {
        Self(AtomicBool::new(false))
    }
    fn enter(&self) -> Active<'_> {
        assert!(!self.0.swap(true, SeqCst), "recursive period gate");
        Active(self)
    }
    fn wait(&self) {
        while self.0.load(SeqCst) {
            core::hint::spin_loop();
        }
    }
}

struct Active<'a>(&'a Flag);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.0.store(false, SeqCst);
    }
}

/// One non-reentrant charge per CPU and one externally serialized closer.
/// Neither callback may re-enter the gate or wait for the runtime lock.
pub struct PeriodGate<const N: usize> {
    closing: Flag,
    active: [Flag; N],
}

impl<const N: usize> PeriodGate<N> {
    pub const fn new() -> Self {
        Self {
            closing: Flag::new(),
            active: [const { Flag::new() }; N],
        }
    }

    pub fn charge(&self, cpu: usize, apply: impl FnOnce()) {
        loop {
            self.closing.wait();
            let _guard = self.active[cpu].enter();
            // In the sequentially consistent order, either the closer sees
            // this flag or this check sees closure (or a finished rollover).
            if !self.closing.0.load(SeqCst) {
                apply();
                return;
            }
        }
    }

    pub fn close(&self, roll: impl FnOnce()) {
        let _guard = self.closing.enter();
        for active in &self.active {
            active.wait();
        }
        roll();
    }

    pub fn is_closing(&self) -> bool {
        self.closing.0.load(SeqCst)
    }
}

impl<const N: usize> Default for PeriodGate<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Nominal LAPIC quantum on the reference QEMU clock.
pub const AP_QUANTUM_US: u64 = 4_000;
/// Stop renewing by the end of one nominal period, including the first slice.
pub const MAX_RENEWALS: u8 = (CPU_PERIOD_US / AP_QUANTUM_US - 1) as u8;

/// Whether sibling `a` used less spare time for its weight than `b`, each
/// given as spare cycles and a weight above zero (ADR 0124).
pub fn lighter(a: (u64, u64), b: (u64, u64)) -> bool {
    // Equal weights, the usual case, cancel out of the products.
    if a.1 == b.1 {
        return a.0 < b.0;
    }
    u128::from(a.0) * u128::from(b.1) < u128::from(b.0) * u128::from(a.1)
}

/// Path entries are (guarantee, charged, limit) in cycles, excluding root.
/// Check every ancestor for a cap even after finding sufficient entitlement.
pub fn renewable(path: impl Iterator<Item = (u64, u64, u64)>, quantum: u64) -> bool {
    let mut enough = false;
    for (guarantee, used, limit) in path {
        if limit != u64::MAX {
            return false;
        }
        enough |= guarantee.saturating_sub(used) >= quantum;
    }
    quantum != 0 && enough
}

/// Units are calibrated cycles. Each row contains the path member's
/// (limit, already charged, outstanding reservations). A zero grant
/// blocks dispatch. None means no finite limit appeared on this path.
pub fn slice_budget(path: impl Iterator<Item = (u64, u64, u64)>, quantum: u64) -> Option<u64> {
    path.filter(|&(limit, _, _)| limit != u64::MAX)
        .map(|(limit, used, held)| limit.saturating_sub(used).saturating_sub(held).min(quantum))
        .min()
}

/// Round up to one tick for a nonempty fractional final slice.
pub fn timer_ticks(grant: u64, quantum: u64, ticks: u32) -> u32 {
    assert!(quantum > 0 && ticks > 0 && grant > 0);
    (u128::from(grant.min(quantum)) * u128::from(ticks)).div_ceil(u128::from(quantum)) as u32
}

/// Placement hint owned by one live task record. Each AP return may
/// authorize at most one longer admission. Never changes a CPU grant.
#[derive(Default)]
pub struct RestartHistory {
    previous: bool,
    repeated: bool,
}

impl RestartHistory {
    pub const fn new() -> Self {
        Self {
            previous: false,
            repeated: false,
        }
    }

    pub fn returned(&mut self, restart: bool) {
        self.repeated = restart && self.previous;
        self.previous = restart;
    }

    pub fn take_window_us(&mut self) -> u64 {
        if core::mem::take(&mut self.repeated) {
            2 * AP_QUANTUM_US
        } else {
            AP_QUANTUM_US
        }
    }
}

#[test]
fn restart_history_is_bounded_and_consumed_once() {
    for bits in 0..256_u16 {
        let mut history = RestartHistory::new();
        for i in 0..8 {
            history.returned(bits & (1 << i) != 0);
            let repeated = i > 0 && (bits >> (i - 1)) & 3 == 3;
            let expected = if repeated { 2 } else { 1 };
            assert_eq!(history.take_window_us(), expected * AP_QUANTUM_US);
            assert_eq!(history.take_window_us(), AP_QUANTUM_US);
        }
    }
    let mut history = RestartHistory::new();
    history.returned(true);
    history.returned(true);
    history.returned(false);
    assert_eq!(history.take_window_us(), AP_QUANTUM_US);
}

/// Placement evidence belongs to one BSP admission. At most one vote
/// per completed worker turn, irrespective of syscall frequency.
#[derive(Default)]
pub struct ServiceTurns {
    once: u8,
    twice: u8,
}

impl ServiceTurns {
    /// Ordinals remain attached to a worker across priority changes.
    pub fn complete(&mut self, worker: usize, used_bsp: bool) {
        assert!(worker < u8::BITS as usize);
        if !used_bsp {
            *self = Self::default();
            return;
        }
        let bit = 1u8 << worker;
        self.twice |= self.once & bit;
        self.once |= bit;
    }

    /// Reconsider once at the placement boundary. The caller checks
    /// competing work and the live accounting period on every turn.
    pub fn reconsider(
        &mut self,
        workers: usize,
        window_us: u64,
        elapsed: u64,
        window: u64,
    ) -> bool {
        let history = core::mem::take(self);
        (1..=8).contains(&workers)
            && u16::from(history.twice) == (1u16 << workers) - 1
            && (window_us == 2 * AP_QUANTUM_US || (workers > 1 && window_us == AP_QUANTUM_US))
            && window != 0
            && elapsed >= window
            && elapsed - window < window
    }
}

#[test]
fn service_turns_expire_without_fresh_worker_progress() {
    for mask in 0..16 {
        for elapsed in [0, 99, 100, 199, 200, u64::MAX] {
            for quanta in [1, 2] {
                let mut turns = ServiceTurns::default();
                for bit in 0..4 {
                    turns.complete(0, mask & (1 << bit) != 0);
                }
                assert_eq!(
                    turns.reconsider(1, quanta * AP_QUANTUM_US, elapsed, 100),
                    mask & 12 == 12 && quanta == 2 && (100..200).contains(&elapsed)
                );
                assert!(!turns.reconsider(1, 2 * AP_QUANTUM_US, 100, 100));
            }
        }
    }
}

#[test]
fn fifo_renewal_needs_two_full_rounds_with_stable_membership() {
    for workers in 2..=8 {
        for missed in 0..=2 * workers {
            let mut turns = ServiceTurns::default();
            for turn in 0..2 * workers {
                turns.complete(turn % workers, turn != missed);
            }
            assert_eq!(
                turns.reconsider(workers, AP_QUANTUM_US, 100, 100),
                missed == 2 * workers
            );
            assert!(!turns.reconsider(workers, AP_QUANTUM_US, 100, 100));
        }
    }
}

#[test]
fn repeated_priority_wins_cannot_vote_for_another_worker() {
    for workers in 2..=8 {
        let mut service = ServiceTurns::default();
        for i in 0..2 * workers {
            service.complete(i % (workers - 1), true);
        }
        assert!(!service.reconsider(workers, AP_QUANTUM_US, 100, 100));
        for worker in (0..workers).rev() {
            service.complete(worker, true);
            service.complete(worker, true);
        }
        assert!(service.reconsider(workers, AP_QUANTUM_US, 100, 100));
        assert!(!service.reconsider(workers, AP_QUANTUM_US, 100, 100));
    }
}
