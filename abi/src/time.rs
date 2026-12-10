//! Time-stamp counter arithmetic for CPU time accounting (ADR 0121). The
//! kernel counts CPU time in TSC cycles and converts it to nanoseconds with
//! the frequency it calibrated against the PIT at startup.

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
