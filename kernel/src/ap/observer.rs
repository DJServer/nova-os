//! An AP that checks the ordinary task runtime under the kernel lock while
//! the BSP runs a program.
//!
//! In probe builds with a ready AP, each program start asks one idle AP to
//! observe. That AP repeatedly takes the kernel lock with its own CPU slot
//! and checks the runtime's scheduling invariants, while the BSP schedules
//! the program's tasks and serves their calls under the same lock. When the
//! program's last task retires, the BSP stops the observer and reports what
//! it saw. See ADR 0111.

use core::{
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
};

use nova_hal::x86;

use super::queue_probe;

/// No observer is wanted or running.
const IDLE: usize = 0;
/// The BSP asked for an observer and no AP has claimed the request yet.
const REQUESTED: usize = 1;
/// The observer runs on CPU slot `state - RUNNING`.
const RUNNING: usize = 2;

/// Pauses between snapshots, so that the BSP also gets the lock uncontended.
const PAUSE: usize = 64;
/// Polls of the BSP for the observer to stop.
#[cfg(feature = "serial-console")]
const STOP_POLLS: usize = 1 << 26;

static AVAILABLE: AtomicBool = AtomicBool::new(false);
static STATE: AtomicUsize = AtomicUsize::new(IDLE);
static STOP: AtomicBool = AtomicBool::new(false);
// One observer publishes these totals before returning to IDLE. The BSP
// resets them only before publishing the next observation request.
static TICKETS: AtomicU64 = AtomicU64::new(0);
static WAITS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOTS: AtomicU64 = AtomicU64::new(0);
static MOST_LIVE: AtomicUsize = AtomicUsize::new(0);
static MOST_RUNNABLE: AtomicUsize = AtomicUsize::new(0);
/// The CPU slot of the last observer.
static OBSERVER: AtomicUsize = AtomicUsize::new(0);
static FAILURE: AtomicU8 = AtomicU8::new(0);

const FAILURES: [&str; 8] = [
    "",
    "a slot is runnable but not queued, or the reverse",
    "a retired slot is runnable",
    "the run queue length differs from the runnable slots",
    "a CPU runs a retired task",
    "a CPU runs a task it does not own",
    "a task waiting for IPC is runnable",
    "a lent task is runnable, retired or unrecorded",
];

fn failure_code(reason: &'static str) -> u8 {
    FAILURES
        .iter()
        .position(|&known| known == reason)
        .map_or(u8::MAX, |code| code as u8)
}

/// Offer observers from now on. The BSP calls this once, after the AP
/// probes, in builds that check the runtime.
pub(crate) fn enable() {
    AVAILABLE.store(true, Ordering::Relaxed);
}

/// The BSP selects the control arm before starting the scenario. This
/// diagnostic boot runs one workload and never requests another observer.
#[cfg(any(
    feature = "lock-profile",
    feature = "period-probe",
    feature = "fixed-work"
))]
pub(crate) fn disable_for_boot() {
    assert_eq!(STATE.load(Ordering::Acquire), IDLE);
    AVAILABLE.store(false, Ordering::Relaxed);
}

/// The CPU slot of the observer running now, if one claimed the request.
#[cfg(feature = "serial-console")]
pub(crate) fn cpu() -> Option<usize> {
    STATE.load(Ordering::Acquire).checked_sub(RUNNING)
}

pub(crate) fn enabled() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

/// Ask an idle AP to observe the program that the BSP just published.
pub(crate) fn start() {
    if !AVAILABLE.load(Ordering::Relaxed) {
        return;
    }
    assert_eq!(
        STATE.load(Ordering::Acquire),
        IDLE,
        "an observer still runs"
    );
    TICKETS.store(0, Ordering::Relaxed);
    WAITS.store(0, Ordering::Relaxed);
    SNAPSHOTS.store(0, Ordering::Relaxed);
    MOST_LIVE.store(0, Ordering::Relaxed);
    MOST_RUNNABLE.store(0, Ordering::Relaxed);
    FAILURE.store(0, Ordering::Relaxed);
    STOP.store(false, Ordering::Relaxed);
    // Publish the request before waking an AP that announced idleness, which
    // checks for it after its announcement.
    STATE.store(REQUESTED, Ordering::SeqCst);
    // SAFETY: The BSP confirmed its local APIC mode before releasing the
    // APs, and wakes only an AP that announced idleness.
    unsafe { super::this_apic().with_sender(|sender| queue_probe::wake_idle(sender, 1)) };
}

/// What an observer saw of one program.
#[cfg(feature = "serial-console")]
pub(crate) struct Report {
    /// The AP that observed, if one claimed the request.
    pub cpu: Option<usize>,
    pub tickets: nova_abi::smp::LockCounts,
    pub snapshots: u64,
    pub most_live: usize,
    pub most_runnable: usize,
    pub failure: Option<&'static str>,
}

/// Stop the observer of the program that just ended, after the BSP removed
/// its runtime, and report what it saw. None if no observer was asked for.
/// Only programs started from the console end, so only console builds stop
/// an observer.
#[cfg(feature = "serial-console")]
pub(crate) fn finish() -> Option<Report> {
    if !AVAILABLE.load(Ordering::Relaxed) {
        return None;
    }
    STOP.store(true, Ordering::SeqCst);
    let mut claimed = true;
    let mut polls = 0;
    loop {
        match STATE.compare_exchange(REQUESTED, IDLE, Ordering::SeqCst, Ordering::SeqCst) {
            // No AP claimed the request before the program ended.
            Ok(_) => {
                claimed = false;
                break;
            }
            Err(IDLE) => break,
            Err(_) => {
                polls += 1;
                assert!(polls < STOP_POLLS, "the runtime observer did not stop");
                core::hint::spin_loop();
            }
        }
    }
    let failure = match FAILURE.load(Ordering::Acquire) {
        0 => None,
        code => Some(
            FAILURES
                .get(usize::from(code))
                .copied()
                .unwrap_or("an unknown runtime check failed"),
        ),
    };
    Some(Report {
        cpu: claimed.then(|| OBSERVER.load(Ordering::Relaxed)),
        tickets: nova_abi::smp::LockCounts {
            acquisitions: TICKETS.load(Ordering::Relaxed),
            waits: WAITS.load(Ordering::Relaxed),
        },
        snapshots: SNAPSHOTS.load(Ordering::Relaxed),
        most_live: MOST_LIVE.load(Ordering::Relaxed),
        most_runnable: MOST_RUNNABLE.load(Ordering::Relaxed),
        failure,
    })
}

/// Whether an observer request waits for an AP. An AP checks this after
/// announcing idleness and before halting.
pub(super) fn requested(cpu: usize) -> bool {
    STATE.load(Ordering::SeqCst) == REQUESTED && eligible(cpu)
}

/// A mailbox sender may queue a task that parked on this AP at any time,
/// and an observer never serves its local queue. Only the AP itself parks
/// tasks there, so the answer cannot turn while it observes.
fn eligible(cpu: usize) -> bool {
    super::loans::parked_on(cpu) == 0 && !super::loans::has_local(cpu)
}

/// Claim a waiting request and observe until the BSP stops the observer.
///
/// # Safety
/// Call on AP `cpu` in ring zero on the bootstrap root `root` with
/// interrupts masked.
pub(super) unsafe fn serve(cpu: usize, root: u64) -> bool {
    if !eligible(cpu) {
        return false;
    }
    if STATE
        .compare_exchange(REQUESTED, RUNNING + cpu, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return false;
    }
    OBSERVER.store(cpu, Ordering::Relaxed);
    // SAFETY: The BSP configured COM1 at boot. This AP writes one formatted
    // line under the transmit lock, while the BSP writes the program's.
    let mut serial = unsafe { nova_hal::Serial::use_initialized() };
    writeln!(serial, "Runtime lock: AP {cpu} observes the program.").unwrap();
    let mut tickets = nova_abi::smp::LockCounts::default();
    while !STOP.load(Ordering::SeqCst) {
        let checked = crate::tasks::check_runtime(
            cpu,
            || {
                // SAFETY: The AP stays on the bootstrap root, which maps its
                // code, stack and data. Reloading CR3 drops translations of
                // object pages that the BSP unmapped before this acquisition.
                unsafe { x86::switch_root(root) }
            },
            &mut tickets,
        );
        match checked {
            Some(Ok(view)) => {
                SNAPSHOTS.fetch_add(1, Ordering::Relaxed);
                MOST_LIVE.fetch_max(view.live, Ordering::Relaxed);
                MOST_RUNNABLE.fetch_max(view.runnable, Ordering::Relaxed);
            }
            Some(Err(reason)) => {
                // Keep the first failure.
                let _ = FAILURE.compare_exchange(
                    0,
                    failure_code(reason),
                    Ordering::Release,
                    Ordering::Relaxed,
                );
            }
            // The BSP removed the runtime and is about to stop this AP.
            None => {}
        }
        for _ in 0..PAUSE {
            core::hint::spin_loop();
        }
    }
    TICKETS.store(tickets.acquisitions, Ordering::Relaxed);
    WAITS.store(tickets.waits, Ordering::Relaxed);
    // Publish the counters with the return to idle.
    STATE.store(IDLE, Ordering::SeqCst);
    true
}
