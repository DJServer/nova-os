//! CPU time accounting (ADR 0121). A task is charged the TSC cycles from the
//! moment a CPU claims its execution until that CPU releases it: its user
//! time and the kernel work done while the CPU owns it. Retirement moves a
//! task's cycles to its domain.
//!
//! Ownership: the frequency and the startup flags are written once by the
//! BSP before any task runs. Each CPU adds only to its own slot of
//! [`CHARGED`]. The program counters are reset by the BSP at a program's
//! start, when no task is live, and read at its end, after every task
//! retired; between those points only atomic adds change them.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use nova_abi::smp::MAX_CPUS;
use nova_abi::time::{calibrated_hz, pit_nanoseconds};
use nova_hal::{Serial, x86};

/// The calibrated TSC frequency in Hz, or zero without a usable TSC.
static HZ: AtomicU64 = AtomicU64::new(0);
static INVARIANT: AtomicBool = AtomicBool::new(false);
/// The TSC when the running program started.
static PROGRAM_START: AtomicU64 = AtomicU64::new(0);
/// Cycles each CPU charged to the running program's tasks.
static CHARGED: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Cycles of the running program's retired tasks.
static RETIRED: AtomicU64 = AtomicU64::new(0);

/// The TSC frequency in Hz, zero if CPU time is not measured.
pub fn hz() -> u64 {
    HZ.load(Ordering::Relaxed)
}

/// This CPU's TSC, or zero if CPU time is not measured. Zero never marks a
/// claim, so a release only charges a claim that was timed.
pub fn now() -> u64 {
    if hz() == 0 {
        return 0;
    }
    // SAFETY: A nonzero frequency means the BSP found a TSC, and every
    // caller runs in ring zero.
    unsafe { x86::tsc::read() }.max(1)
}

/// Calibrate the TSC against PIT channel 2 once, on the first program's
/// start, and report the result.
///
/// # Safety
/// Call on the BSP at ring zero with interrupts masked, before any task
/// runs and before any AP reads the clock. Nothing else uses PIT channel 2.
pub unsafe fn calibrate(serial: &mut Serial) {
    if hz() != 0 {
        return;
    }
    if !x86::tsc::available() {
        writeln!(serial, "CPU time: unavailable (no TSC).").unwrap();
        return;
    }
    // SAFETY: The caller is the BSP alone at ring zero with IF clear.
    let Some((cycles, counts)) = (unsafe { x86::tsc::calibrate() }) else {
        writeln!(
            serial,
            "CPU time: unavailable (PIT channel 2 never finished)."
        )
        .unwrap();
        return;
    };
    let Some(hz) = calibrated_hz(cycles, counts) else {
        writeln!(serial, "CPU time: unavailable (TSC did not advance).").unwrap();
        return;
    };
    let invariant = x86::tsc::invariant();
    INVARIANT.store(invariant, Ordering::Relaxed);
    HZ.store(hz, Ordering::Relaxed);
    writeln!(
        serial,
        "CPU time: TSC at {} kHz, calibrated over {} us of PIT channel 2; invariant TSC: {}.",
        hz / 1000,
        pit_nanoseconds(counts) / 1000,
        if invariant { "yes" } else { "no" },
    )
    .unwrap();
}

/// Reset the program counters as a program starts. Call on the BSP with no
/// live task.
pub fn begin_program() {
    for charged in &CHARGED {
        charged.store(0, Ordering::Relaxed);
    }
    RETIRED.store(0, Ordering::Relaxed);
    PROGRAM_START.store(now(), Ordering::Relaxed);
}

/// Record that CPU `cpu`, the caller, charged `cycles` to a task.
pub fn charge(cpu: usize, cycles: u64) {
    CHARGED[cpu].fetch_add(cycles, Ordering::Relaxed);
}

/// Record a retired task's cycles.
pub fn retire(cycles: u64) {
    RETIRED.fetch_add(cycles, Ordering::Relaxed);
}

#[cfg(feature = "serial-console")]
/// The CPU time of `cycles` in nanoseconds.
pub fn as_nanoseconds(cycles: u64) -> u64 {
    nova_abi::time::nanoseconds(cycles, hz())
}

#[cfg(feature = "serial-console")]
/// Report the program's CPU time after its last task retired. `domains`
/// holds the cycles its domains were charged, if it has domains. Measure a
/// fresh PIT window with the calibrated frequency as a check.
///
/// # Safety
/// As for [`calibrate`]: the BSP at ring zero with IF clear, with no task
/// live and nothing else on PIT channel 2.
pub unsafe fn report(serial: &mut Serial, domains: Option<u64>) {
    if hz() == 0 {
        return;
    }
    let elapsed = now().wrapping_sub(PROGRAM_START.load(Ordering::Relaxed));
    let bsp = CHARGED[crate::tasks::BOOTSTRAP_CPU_SLOT].load(Ordering::Relaxed);
    let (mut aps, mut busiest, mut cpus) = (0_u64, 0_u64, 0);
    for (cpu, charged) in CHARGED.iter().enumerate() {
        let charged = charged.load(Ordering::Relaxed);
        if cpu != crate::tasks::BOOTSTRAP_CPU_SLOT && charged != 0 {
            aps += charged;
            cpus += 1;
            busiest = busiest.max(charged);
        }
    }
    let retired = RETIRED.load(Ordering::Relaxed);
    assert_eq!(
        bsp + aps,
        retired,
        "CPUs charged other cycles than tasks retired with"
    );
    if let Some(domains) = domains {
        assert_eq!(
            domains, retired,
            "domains hold other cycles than tasks retired with"
        );
    }
    // SAFETY: The caller is the BSP alone on PIT channel 2 with IF clear.
    let window = unsafe { x86::tsc::calibrate() }.map_or(0, |(cycles, _)| as_nanoseconds(cycles));
    let us = |cycles| as_nanoseconds(cycles) / 1000;
    writeln!(
        serial,
        "CPU time: tasks were charged {} us on the BSP and {} us on {cpus} APs, at most {} us on one, of {} us elapsed; retired tasks held {} us and their domains {} us; a 10 ms PIT window measured {} us.",
        us(bsp),
        us(aps),
        us(busiest),
        us(elapsed),
        us(retired),
        domains.map_or(0, us),
        window / 1000,
    )
    .unwrap();
}
