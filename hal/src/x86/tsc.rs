//! The time-stamp counter as the CPU time source (ADR 0121).

use core::arch::x86_64::{__cpuid, _rdtsc};
use nova_abi::time::CALIBRATION_COUNTS;

use crate::{input, output};

const PIT_CHANNEL_2: u16 = 0x42;
const PIT_COMMAND: u16 = 0x43;
/// Port B of the PC: bit 0 gates PIT channel 2, bit 1 drives the speaker
/// from it and bit 5 reads its output.
const PORT_B: u16 = 0x61;
const GATE: u8 = 1 << 0;
const SPEAKER: u8 = 1 << 1;
const OUTPUT: u8 = 1 << 5;
/// Reads of port B before the calibration gives up on a PIT that never
/// reaches zero. Each read takes about a microsecond on hardware, so this
/// is far beyond the 10 ms window.
const MAX_POLLS: u32 = 100_000_000;
/// TSC cycles before a physical machine's calibration gives up, a few
/// seconds. Port reads there are too slow to exhaust [`MAX_POLLS`].
#[cfg(feature = "hardware")]
const MAX_CYCLES: u64 = 1 << 33;

/// Whether CPUID reports a time-stamp counter.
pub fn available() -> bool {
    __cpuid(1).edx & (1 << 4) != 0
}

/// Whether CPUID reports an invariant TSC, which ticks at a constant rate
/// in every power state and is synchronized across the package.
pub fn invariant() -> bool {
    __cpuid(0x8000_0000).eax >= 0x8000_0007 && __cpuid(0x8000_0007).edx & (1 << 8) != 0
}

/// Read this CPU's time-stamp counter.
///
/// # Safety
/// Call at ring zero after [`available`] returned true.
pub unsafe fn read() -> u64 {
    // SAFETY: The caller checked that the TSC exists; RDTSC has no side
    // effects.
    unsafe { _rdtsc() }
}

/// Count TSC cycles while PIT channel 2 counts down
/// [`CALIBRATION_COUNTS`] input clocks, about 10 ms. Return the cycles and
/// the PIT counts, or None if the PIT never finished. Port B is restored
/// and the speaker stays silent.
///
/// # Safety
/// Call at ring zero with interrupts masked on one CPU only, after
/// [`available`] returned true. Nothing else may use PIT channel 2.
pub unsafe fn calibrate() -> Option<(u64, u64)> {
    let saved = input(PORT_B);
    // Gate low stops channel 2 while it is loaded; the speaker stays off.
    output(PORT_B, saved & !(GATE | SPEAKER));
    // Channel 2, low then high byte, mode 0 (interrupt on terminal count):
    // the output goes high when the count reaches zero.
    output(PIT_COMMAND, 0b1011_0000);
    let [low, high] = CALIBRATION_COUNTS.to_le_bytes();
    output(PIT_CHANNEL_2, low);
    output(PIT_CHANNEL_2, high);
    // SAFETY: The caller checked that the TSC exists.
    let start = unsafe { read() };
    output(PORT_B, (saved & !SPEAKER) | GATE);
    let mut polls = 0;
    let finished = loop {
        if input(PORT_B) & OUTPUT != 0 {
            break true;
        }
        polls += 1;
        if polls == MAX_POLLS {
            break false;
        }
        // SAFETY: As above.
        #[cfg(feature = "hardware")]
        if unsafe { read() }.wrapping_sub(start) > MAX_CYCLES {
            break false;
        }
    };
    // SAFETY: As above.
    let end = unsafe { read() };
    output(PORT_B, saved);
    finished.then(|| (end.wrapping_sub(start), u64::from(CALIBRATION_COUNTS)))
}

/// The TSC frequency in Hz that CPUID reports, if it does.
#[cfg(feature = "hardware")]
pub fn reported_hz() -> Option<u64> {
    let maximum = __cpuid(0).eax;
    if maximum < 0x15 {
        return None;
    }
    let ratio = __cpuid(0x15);
    let base = if maximum >= 0x16 {
        __cpuid(0x16).eax & 0xffff
    } else {
        0
    };
    nova_abi::time::cpuid_hz((ratio.eax, ratio.ebx, ratio.ecx), base)
}
