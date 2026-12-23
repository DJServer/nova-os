//! CPU time accounting (ADR 0121). A task is charged the TSC cycles from the
//! moment a CPU claims its execution until that CPU releases it: its user
//! time and the kernel work done while the CPU owns it. Retirement moves a
//! task's cycles to its domain.
//!
//! A domain's CPU limit bounds the time its subtree is charged per period
//! (ADR 0122). Each release adds its cycles to the period counters of the
//! task's domain and every domain above it; the scheduler throttles a task
//! whose domain or an ancestor reached its limit until the next period.
//!
//! A domain's CPU guarantee is time its subtree runs first (ADR 0123): a
//! task is entitled while a domain from its own up to, not including, the
//! root has used less than its guarantee this period, and the scheduler
//! takes entitled tasks before the others.
//!
//! Time beyond the guarantees is shared by weight (ADR 0124). A domain's
//! spare time is what its subtree used this period beyond its guarantee.
//! Of two ordinary tasks, the scheduler prefers the one whose domain, or
//! whose ancestor where the two paths part, has used the least spare time
//! for its weight.
//!
//! Ownership: the frequency and the startup flags are written once by the
//! BSP before any task runs. Each CPU adds only to its own slot of
//! [`CHARGED`]. The program counters are reset by the BSP at a program's
//! start, when no task is live, and read at its end, after every task
//! retired; between those points only atomic adds change them.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::scheduler_storage::accounts;
use nova_abi::smp::MAX_CPUS;
use nova_abi::time::{CPU_PERIOD_US, SYSTEM_CPU_US, calibrated_hz, pit_nanoseconds};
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

/// No domain or no parent.
pub const NO_DOMAIN: u16 = u16::MAX;
/// The TSC when the current period started.
static PERIOD_START: AtomicU64 = AtomicU64::new(0);
/// Each CPU publishes a charge with interrupts masked. Only the runtime
/// lock holder closes the period. Charges never acquire the runtime lock.
static LEDGER: nova_abi::time::PeriodGate<MAX_CPUS> = nova_abi::time::PeriodGate::new();
/// Root cycles closed by rollover, read at quiescence.
static CLOSED: AtomicU64 = AtomicU64::new(0);
/// Periods rolled, tasks throttled and entitled tasks queued again at a
/// period's start in the running program.
static PERIODS: AtomicU64 = AtomicU64::new(0);
// Only the runtime owner changes reservation totals. Reset before
// publication and reconcile after the final loan has returned.
static GRANTED: AtomicU64 = AtomicU64::new(0);
static RETURNED: AtomicU64 = AtomicU64::new(0);
static THROTTLES: AtomicU64 = AtomicU64::new(0);
static PROMOTIONS: AtomicU64 = AtomicU64::new(0);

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

/// The TSC when the calibration finished.
static CLOCK_START: AtomicU64 = AtomicU64::new(0);

/// Nanoseconds since the calibration, if CPU time is measured.
pub fn clock_nanoseconds() -> Option<u64> {
    (hz() != 0).then(|| {
        nova_abi::time::nanoseconds(
            now().wrapping_sub(CLOCK_START.load(Ordering::Relaxed)),
            hz(),
        )
    })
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
    let window = unsafe { x86::tsc::calibrate() };
    #[cfg(feature = "hardware")]
    let window = checked_window(serial, window);
    let Some((cycles, counts)) = window else {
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
    CLOCK_START.store(now(), Ordering::Relaxed);
    writeln!(
        serial,
        "CPU time: TSC at {} kHz, calibrated over {} us of PIT channel 2; invariant TSC: {}.",
        hz / 1000,
        pit_nanoseconds(counts) / 1000,
        if invariant { "yes" } else { "no" },
    )
    .unwrap();
}

/// The PIT window, or an equal one from the frequency CPUID reports if the
/// PIT is stopped or disagrees with it.
#[cfg(feature = "hardware")]
fn checked_window(serial: &mut Serial, window: Option<(u64, u64)>) -> Option<(u64, u64)> {
    let measured = window.and_then(|(cycles, counts)| calibrated_hz(cycles, counts));
    let reported = x86::tsc::reported_hz();
    let hz = nova_abi::time::trusted_hz(measured, reported)?;
    if Some(hz) == measured {
        return window;
    }
    writeln!(
        serial,
        "CPU time: PIT gave {} kHz; using CPUID.",
        measured.unwrap_or(0) / 1000
    )
    .unwrap();
    Some((hz, nova_abi::time::PIT_HZ))
}

/// Reset the program counters as a program starts. Call on the BSP with no
/// live task.
pub fn begin_program() {
    for charged in &CHARGED {
        charged.store(0, Ordering::Relaxed);
    }
    RETIRED.store(0, Ordering::Relaxed);
    PROGRAM_START.store(now(), Ordering::Relaxed);
    PERIOD_START.store(now(), Ordering::Relaxed);
    CLOSED.store(0, Ordering::Relaxed);
    PERIODS.store(0, Ordering::Relaxed);
    GRANTED.store(0, Ordering::Relaxed);
    RETURNED.store(0, Ordering::Relaxed);
    THROTTLES.store(0, Ordering::Relaxed);
    PROMOTIONS.store(0, Ordering::Relaxed);
    for row in accounts() {
        row.used.store(0, Ordering::Relaxed);
    }
    // The permanent domains: the root, and the system domain below it.
    // Created domains are recorded by `add_domain`.
    add_domain(nova_abi::domains::ROOT, None);
    add_domain(nova_abi::domains::SYSTEM, Some(nova_abi::domains::ROOT));
    set_guarantee(nova_abi::domains::SYSTEM, SYSTEM_CPU_US);
    crate::cpusets::begin_program();
}

/// Cycles in `us` microseconds, at least one, or `u64::MAX` for `None`.
fn cycles_of(us: Option<u64>) -> u64 {
    us.map_or(u64::MAX, |us| {
        u64::try_from(u128::from(us) * u128::from(hz()) / 1_000_000)
            .unwrap_or(u64::MAX)
            .max(1)
    })
}

/// Record domain `index` below `parent`, with no guarantee, no limit and
/// nothing used.
/// Call under the kernel lock when the domain is created.
pub fn add_domain(index: usize, parent: Option<usize>) {
    assert_eq!(
        accounts()[index].held.load(Ordering::Relaxed),
        0,
        "reusing leased domain"
    );
    accounts()[index].parent.store(
        parent.map_or(NO_DOMAIN, |parent| parent as u16),
        Ordering::Relaxed,
    );
    accounts()[index].limit.store(u64::MAX, Ordering::Relaxed);
    accounts()[index].guarantee.store(0, Ordering::Relaxed);
    accounts()[index]
        .weight
        .store(nova_abi::domains::DEFAULT_CPU_WEIGHT, Ordering::Relaxed);
    accounts()[index].used.store(0, Ordering::Relaxed);
}

#[cfg(feature = "serial-console")]
/// Set domain `index`'s CPU weight. Call under the kernel lock.
pub fn set_weight(index: usize, weight: u64) {
    accounts()[index].weight.store(weight, Ordering::Relaxed);
}

/// The domains from the root's child down to `domain`, in that order, and
/// how many there are. Empty for the root and for no domain.
fn path(domain: u16) -> ([u16; nova_abi::domains::MAX_DEPTH as usize + 1], usize) {
    let mut path = [NO_DOMAIN; nova_abi::domains::MAX_DEPTH as usize + 1];
    let mut length = 0;
    let mut current = domain;
    while current != NO_DOMAIN {
        let parent = accounts()[usize::from(current)]
            .parent
            .load(Ordering::Relaxed);
        if parent == NO_DOMAIN || length == path.len() {
            break;
        }
        path[length] = current;
        length += 1;
        current = parent;
    }
    path[..length].reverse();
    (path, length)
}

#[cfg(feature = "serial-console")]
pub(crate) fn ordinary_path(domain: u16) -> bool {
    local_policy(domain) == nova_abi::time::LocalPolicy::Ordinary
}

#[cfg(feature = "serial-console")]
pub(crate) fn unreserved_path(domain: u16) -> bool {
    local_policy(domain) != nova_abi::time::LocalPolicy::Shared
}

pub(crate) fn local_policy(domain: u16) -> nova_abi::time::LocalPolicy {
    let (ids, n) = path(domain);
    nova_abi::time::LocalPolicy::classify(ids[..n].iter().map(|&id| {
        let row = &accounts()[usize::from(id)];
        (
            row.guarantee.load(Ordering::Relaxed),
            row.limit.load(Ordering::Relaxed),
            row.weight.load(Ordering::Relaxed),
        )
    }))
}

/// The domain below the root on domain `domain`'s path, or [`NO_DOMAIN`]
/// for the root and for tasks without a domain: the tenant that may hold
/// an exclusive CPU set for it (ADR 0125).
pub fn tenant_of(domain: u16) -> u16 {
    let (path, length) = path(domain);
    if length == 0 { NO_DOMAIN } else { path[0] }
}

/// One reading of what a domain's place among its siblings depends on.
/// Charges on other CPUs may move on meanwhile, as they may right after a
/// decision. All comparisons of one pick use the same reading.
pub struct Share {
    domain: u16,
    parent: u16,
    /// Cycles the subtree used this period beyond its guarantee.
    spare: u64,
    weight: u64,
}

pub fn share(domain: u16) -> Share {
    if domain == NO_DOMAIN {
        return Share {
            domain,
            parent: NO_DOMAIN,
            spare: 0,
            weight: 0,
        };
    }
    let row = &accounts()[usize::from(domain)];
    Share {
        domain,
        parent: row.parent.load(Ordering::Relaxed),
        spare: row
            .used
            .load(Ordering::Relaxed)
            .saturating_sub(row.guarantee.load(Ordering::Relaxed)),
        weight: row.weight.load(Ordering::Relaxed),
    }
}

impl Share {
    /// [`runs_before`] for the domains of `self` and `other`. Siblings need
    /// no further reading of their accounts.
    pub fn runs_before(&self, other: &Self) -> bool {
        if self.domain == other.domain {
            return false;
        }
        if self.parent != NO_DOMAIN && self.parent == other.parent {
            return self.lighter(other);
        }
        runs_before(self.domain, other.domain)
    }

    fn lighter(&self, other: &Self) -> bool {
        nova_abi::time::lighter((self.spare, self.weight), (other.spare, other.weight))
    }
}

/// Whether an ordinary task of domain `a` should run before one of domain
/// `b` (ADR 0124). Where the two paths from the root part, the sibling
/// that used less spare time for its weight comes first. Tasks of one
/// domain, of a domain and its ancestor, or without a domain, tie.
pub fn runs_before(a: u16, b: u16) -> bool {
    if a == b {
        return false;
    }
    // Siblings diverge at the leaves. Avoid building both full paths
    // for every peer comparison during a local queue refill.
    if a == NO_DOMAIN || b == NO_DOMAIN {
        return false;
    }
    let (left, right) = (share(a), share(b));
    if left.parent != NO_DOMAIN && left.parent == right.parent {
        return left.lighter(&right);
    }
    let ((left, left_length), (right, right_length)) = (path(a), path(b));
    let Some(level) = (0..left_length.min(right_length)).find(|&level| left[level] != right[level])
    else {
        return false;
    };
    share(left[level]).lighter(&share(right[level]))
}

/// Set domain `index`'s CPU guarantee to `us` microseconds per period.
/// Call under the kernel lock.
pub fn set_guarantee(index: usize, us: u64) {
    let cycles = if us == 0 { 0 } else { cycles_of(Some(us)) };
    accounts()[index].guarantee.store(cycles, Ordering::Relaxed);
}

/// Whether a task of `domain` is entitled: a domain from `domain` up to,
/// not including, the root has used less than its guarantee this period.
/// A task without a domain never is.
pub fn entitled(domain: u16) -> bool {
    let mut current = domain;
    while current != NO_DOMAIN {
        let index = usize::from(current);
        let parent = accounts()[index].parent.load(Ordering::Relaxed);
        if parent == NO_DOMAIN {
            return false;
        }
        let guarantee = accounts()[index].guarantee.load(Ordering::Relaxed);
        if guarantee != 0 && accounts()[index].used.load(Ordering::Relaxed) < guarantee {
            return true;
        }
        current = parent;
    }
    false
}

/// The BSP samples under scheduler ownership. A change invalidates
/// its quota-only idle decision, even if the new period is still open.
pub(crate) fn period_start() -> u64 {
    PERIOD_START.load(Ordering::Acquire)
}

#[cfg(feature = "serial-console")]
pub(crate) fn placement_cycles(window_us: u64) -> u64 {
    cycles_of(Some(window_us))
}

pub(crate) fn period_open(start: u64) -> bool {
    hz() != 0 && now().wrapping_sub(start) < cycles_of(Some(CPU_PERIOD_US))
}

/// The running loan keeps its ancestor path alive. As for ordinary
/// entitlement, concurrent charges can change this advisory decision.
pub fn can_renew(domain: u16, uncontested: bool) -> bool {
    // An expired ledger needs a scheduler transaction. Never extend
    // execution on the strength of the previous period's guarantees.
    if !period_open(period_start()) {
        return false;
    }
    let mut current = domain;
    let mut path = core::iter::from_fn(|| {
        if current == NO_DOMAIN {
            return None;
        }
        let account = &accounts()[usize::from(current)];
        current = account.parent.load(Ordering::Relaxed);
        if current == NO_DOMAIN {
            return None; // Root capacity is not a guarantee.
        }
        Some((
            account.guarantee.load(Ordering::Relaxed),
            account.used.load(Ordering::Relaxed),
            account.limit.load(Ordering::Relaxed),
        ))
    });
    if uncontested {
        return hz() != 0 && path.all(|(_, _, limit)| limit == u64::MAX);
    }
    nova_abi::time::renewable(path, cycles_of(Some(nova_abi::time::AP_QUANTUM_US)))
}

/// Count an entitled task queued again in the guaranteed band at the
/// start of a period.
pub fn note_promotion() {
    PROMOTIONS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "serial-console")]
/// Set domain `index`'s CPU limit to `us` microseconds per period, or none.
/// Call under the kernel lock.
pub fn set_limit(index: usize, us: Option<u64>) {
    accounts()[index]
        .limit
        .store(cycles_of(us), Ordering::Relaxed);
}

/// Add `cycles` to the period counters of `domain` and every domain above
/// it. Any CPU calls this as it releases a task of `domain`.
pub fn charge_domain(cpu: usize, domain: u16, cycles: u64) {
    LEDGER.charge(cpu, || {
        let mut current = domain;
        while current != NO_DOMAIN {
            let index = usize::from(current);
            accounts()[index].used.fetch_add(cycles, Ordering::Relaxed);
            current = accounts()[index].parent.load(Ordering::Relaxed);
        }
    });
}

/// Whether `domain` or a domain above it reached its limit this period,
/// counting `extra` cycles not charged yet.
pub fn over_limit(domain: u16, extra: u64) -> bool {
    let mut current = domain;
    while current != NO_DOMAIN {
        let index = usize::from(current);
        let limit = accounts()[index].limit.load(Ordering::Relaxed);
        if limit != u64::MAX
            && accounts()[index]
                .used
                .load(Ordering::Relaxed)
                .saturating_add(accounts()[index].held.load(Ordering::Relaxed))
                .saturating_add(extra)
                >= limit
        {
            return true;
        }
        current = accounts()[index].parent.load(Ordering::Relaxed);
    }
    false
}

/// The shared disk issuer leaves the first half-period to active
/// reservations under contention. The runtime lock serializes rollover.
#[cfg(feature = "serial-console")]
pub fn early_io_window(extend: bool) -> bool {
    let deadline = if extend {
        CPU_PERIOD_US * 3 / 4
    } else {
        CPU_PERIOD_US / 2
    };
    now().wrapping_sub(PERIOD_START.load(Ordering::Relaxed)) < cycles_of(Some(deadline))
}

/// Start a new period if the current one ended, clearing every domain's
/// counter, and return whether it did. Call under the kernel lock.
pub fn roll_period(#[cfg(feature = "period-probe")] sample: impl FnOnce(u64, u64)) -> bool {
    let period = cycles_of(Some(CPU_PERIOD_US));
    let now = now();
    let start = PERIOD_START.load(Ordering::Relaxed);
    if hz() == 0 || now.wrapping_sub(start) < period {
        return false;
    }
    LEDGER.close(|| {
        let now = self::now();
        CLOSED.fetch_add(
            accounts()[nova_abi::domains::ROOT]
                .used
                .load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        #[cfg(feature = "period-probe")]
        {
            let base = CLOCK_START.load(Ordering::Relaxed);
            sample(
                as_nanoseconds(start.wrapping_sub(base)),
                as_nanoseconds(now.wrapping_sub(base)),
            );
        }
        // Skipped periods are not owed: the next one starts now.
        PERIOD_START.store(now, Ordering::Release);
        for row in accounts() {
            #[cfg(feature = "benchmark")]
            crate::tasks::domain_metrics::close_period(row, start);
            row.used.store(0, Ordering::Relaxed);
        }
        PERIODS.fetch_add(1, Ordering::Relaxed);
    });
    true
}

#[cfg(feature = "period-probe")]
pub fn period_us(index: usize) -> u64 {
    as_nanoseconds(accounts()[index].used.load(Ordering::Relaxed)) / 1000
}

/// Count a task the scheduler throttled.
pub fn note_throttle() {
    THROTTLES.fetch_add(1, Ordering::Relaxed);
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
    assert!(
        accounts()
            .iter()
            .all(|a| a.held.load(Ordering::Relaxed) == 0),
        "unsettled AP budget"
    );
    let issued = GRANTED.load(Ordering::Relaxed);
    let settled = RETURNED.load(Ordering::Relaxed);
    assert_eq!(issued, settled, "AP reservations out of balance");
    if issued != 0 {
        writeln!(serial, "AP reserved cycles: {issued} settled {settled}").unwrap();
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
            CLOSED.load(Ordering::Relaxed)
                + accounts()[nova_abi::domains::ROOT]
                    .used
                    .load(Ordering::Relaxed),
            retired,
            "period ledger drift"
        );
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
    writeln!(
        serial,
        "CPU limits: {} periods of {} ms rolled, tasks were throttled {} times and entitled tasks were moved ahead {} times.",
        PERIODS.load(Ordering::Relaxed),
        CPU_PERIOD_US / 1000,
        THROTTLES.load(Ordering::Relaxed),
        PROMOTIONS.load(Ordering::Relaxed),
    )
    .unwrap();
    #[cfg(feature = "serial-console")]
    crate::cpusets::report(serial);
}

/// Reserve one AP dispatch while holding the runtime lock. Path membership
/// is stable until the matching return. Uncapped loans have zero escrow.
pub fn reserve_slice(domain: u16) -> Option<u64> {
    let (ids, n) = path(domain);
    let rows = || ids[..n].iter().map(|&id| &accounts()[usize::from(id)]);
    let quantum = cycles_of(Some(nova_abi::time::AP_QUANTUM_US));
    let available = nova_abi::time::slice_budget(
        rows().map(|a| {
            (
                a.limit.load(Ordering::Relaxed),
                a.used.load(Ordering::Relaxed),
                a.held.load(Ordering::Relaxed),
            )
        }),
        quantum,
    );
    match available {
        None => Some(0),
        Some(0) => None,
        Some(grant) => {
            // Include uncapped ancestors too. A policy change while this
            // slice runs must not change which rows receive the refund.
            for a in rows() {
                a.held.fetch_add(grant, Ordering::Relaxed);
            }
            GRANTED.fetch_add(grant, Ordering::Relaxed);
            Some(grant)
        }
    }
}

/// Release the reservation under the runtime lock. Running time has its
/// own ledger entry, including time beyond the programmed timer.
pub fn return_slice(domain: u16, grant: u64) {
    if grant == 0 {
        return;
    }
    RETURNED.fetch_add(grant, Ordering::Relaxed);
    let (ids, n) = path(domain);
    for &id in &ids[..n] {
        let row = &accounts()[usize::from(id)];
        assert!(
            row.held.fetch_sub(grant, Ordering::Relaxed) >= grant,
            "unmatched AP budget return"
        );
    }
}

pub fn slice_timer(grant: u64, ticks: u32) -> u32 {
    if grant == 0 {
        return ticks;
    }
    nova_abi::time::timer_ticks(grant, cycles_of(Some(nova_abi::time::AP_QUANTUM_US)), ticks)
}
