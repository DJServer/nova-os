//! Exclusive CPU sets (ADR 0125).
//!
//! A tenant, a child of the root, may hold a set of whole cores: every
//! hardware thread of each. Only tasks of the tenant's subtree run on those
//! CPUs, and its tasks run on no other AP. The BSP's core stays shared, and
//! the BSP may still serve any task's restarted system calls. The scheduler
//! keeps tasks to their CPUs at placement, at stealing and when it lends a
//! task to an AP; each AP counts, as it starts a task, whether the task was
//! allowed there, which is how the sets are verified.
//!
//! The owner of each CPU is written by the kernel lock's holder, which then
//! moves the tasks that the change disallows. An AP reads it when it starts
//! a lent task, after the lock holder published the loan with sequentially
//! consistent ordering, so the AP sees the owner that held at the offer.

#[cfg(feature = "serial-console")]
use core::fmt::Write;
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering};

use crate::scheduler_storage::accounts;
use nova_abi::smp::{AtomicCpuMask, CpuMask, MAX_CPUS};
#[cfg(feature = "serial-console")]
use nova_hal::Serial;
use nova_hal::x86;

use crate::cputime::{NO_DOMAIN, tenant_of};
use crate::tasks::BOOTSTRAP_CPU_SLOT;

/// The APIC ID of each CPU slot, recorded at startup, or [`ABSENT`].
static APIC: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(ABSENT) }; MAX_CPUS];
const ABSENT: u32 = u32::MAX;
/// The low APIC ID bits that number a core's hardware threads.
static SMT_SHIFT: AtomicU32 = AtomicU32::new(0);
/// The tenant each CPU is dedicated to, or [`NO_DOMAIN`] for a shared CPU.
static OWNER: [AtomicU16; MAX_CPUS] = [const { AtomicU16::new(NO_DOMAIN) }; MAX_CPUS];
/// Every dedicated CPU.
static DEDICATED: AtomicCpuMask = AtomicCpuMask::new();
/// Counts of the current program: sets given, and task starts on APs by
/// whether the AP allowed the task.
static SETS: AtomicU64 = AtomicU64::new(0);
static MOST_DEDICATED: AtomicU64 = AtomicU64::new(0);
static OWN_RUNS: AtomicU64 = AtomicU64::new(0);
static FOREIGN_RUNS: AtomicU64 = AtomicU64::new(0);
static ESCAPED_RUNS: AtomicU64 = AtomicU64::new(0);

/// Record that CPU slot `cpu` has APIC ID `apic`. The BSP calls this before
/// it lends any task.
pub(crate) fn record_cpu(cpu: usize, apic: u32) {
    APIC[cpu].store(apic, Ordering::Relaxed);
}

/// AP slots are assigned consecutively from one before user execution.
pub(crate) fn has_ap() -> bool {
    APIC[1].load(Ordering::Relaxed) != ABSENT
}

/// The CPUs that can run tasks: the BSP and every recorded AP, or only the
/// BSP if the APs did not pass their checks.
#[cfg(feature = "hardware")]
pub(crate) fn present() -> usize {
    let aps = APIC[1..]
        .iter()
        .filter(|apic| apic.load(Ordering::Relaxed) != ABSENT)
        .count();
    if crate::ap::loans::enabled() {
        1 + aps
    } else {
        1
    }
}

/// Record the BSP's APIC ID and the SMT shift, which CPUID reports alike on
/// every CPU of a homogeneous machine.
pub(crate) fn record_bsp() {
    if let Some(apic) = x86::local_apic_id() {
        record_cpu(BOOTSTRAP_CPU_SLOT, apic);
    }
    SMT_SHIFT.store(x86::smt_shift(), Ordering::Relaxed);
}

/// Return every CPU to the shared pool as a program starts, with no task
/// live, and reset the counts.
pub(crate) fn begin_program() {
    for cpu in DEDICATED.load(Ordering::Relaxed).iter() {
        OWNER[cpu].store(NO_DOMAIN, Ordering::Relaxed);
        DEDICATED.remove(cpu, Ordering::Relaxed);
    }
    for row in accounts() {
        row.holds.store(false, Ordering::Relaxed);
    }
    for counter in [
        &SETS,
        &MOST_DEDICATED,
        &OWN_RUNS,
        &FOREIGN_RUNS,
        &ESCAPED_RUNS,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
}

/// Every dedicated CPU.
pub(crate) fn dedicated() -> CpuMask {
    DEDICATED.load(Ordering::Relaxed)
}

/// The tenant whose set confines tasks of domain `domain`, or
/// [`NO_DOMAIN`] if they use the shared CPUs.
pub(crate) fn set_of(domain: u16) -> u16 {
    if DEDICATED.load(Ordering::Relaxed).is_empty() {
        return NO_DOMAIN;
    }
    let tenant = tenant_of(domain);
    if tenant != NO_DOMAIN
        && accounts()[usize::from(tenant)]
            .holds
            .load(Ordering::Relaxed)
    {
        tenant
    } else {
        NO_DOMAIN
    }
}

/// The CPUs of `candidates` that run tasks confined by `set`: the set's
/// CPUs, or with [`NO_DOMAIN`] the shared ones.
pub(crate) fn members(set: u16, candidates: CpuMask) -> CpuMask {
    let dedicated = DEDICATED.load(Ordering::Relaxed);
    if set == NO_DOMAIN {
        return candidates.without(&dedicated);
    }
    let mut cpus = CpuMask::EMPTY;
    for cpu in dedicated.iter() {
        if OWNER[cpu].load(Ordering::Relaxed) == set {
            cpus.insert(cpu);
        }
    }
    cpus.and(&candidates)
}

/// The CPUs of `candidates` that may run a task of domain `domain`.
pub(crate) fn allowed_among(domain: u16, candidates: CpuMask) -> CpuMask {
    members(set_of(domain), candidates)
}

/// The CPUs of `candidates` that run the same tasks as CPU `cpu`: from
/// whose queues `cpu` may steal.
pub(crate) fn peers(cpu: usize, candidates: CpuMask) -> CpuMask {
    members(OWNER[cpu].load(Ordering::Relaxed), candidates)
}

/// Whether CPU `cpu` may run a task of domain `domain`. The BSP runs any.
pub(crate) fn allows(cpu: usize, domain: u16) -> bool {
    cpu == BOOTSTRAP_CPU_SLOT || OWNER[cpu].load(Ordering::Relaxed) == set_of(domain)
}

/// Whether tenant `domain` holds a set.
#[cfg(feature = "serial-console")]
pub(crate) fn holds(domain: usize) -> bool {
    accounts()[domain].holds.load(Ordering::Relaxed)
}

/// Choose `cores` whole cores whose every thread is in `eligible` and
/// shared, never the BSP's core.
#[cfg(feature = "serial-console")]
pub(crate) fn choose(cores: usize, eligible: CpuMask) -> Option<CpuMask> {
    let apic_ids: [Option<u32>; MAX_CPUS] = core::array::from_fn(|cpu| {
        let apic = APIC[cpu].load(Ordering::Relaxed);
        (apic != ABSENT).then_some(apic)
    });
    let mut eligible = eligible.without(&DEDICATED.load(Ordering::Relaxed));
    eligible.remove(BOOTSTRAP_CPU_SLOT);
    nova_abi::smp::choose_cores(
        &apic_ids,
        &eligible,
        SMT_SHIFT.load(Ordering::Relaxed),
        cores,
    )
}

/// The APIC ID of CPU slot `cpu`.
#[cfg(feature = "serial-console")]
pub(crate) fn apic_id(cpu: usize) -> u32 {
    APIC[cpu].load(Ordering::Relaxed)
}

/// Dedicate `cpus` to tenant `domain`. The caller holds the kernel lock
/// and moves the tasks the change disallows next.
#[cfg(feature = "serial-console")]
pub(crate) fn dedicate(domain: usize, cpus: &CpuMask) {
    for cpu in cpus.iter() {
        assert_eq!(OWNER[cpu].load(Ordering::Relaxed), NO_DOMAIN);
        OWNER[cpu].store(domain as u16, Ordering::Relaxed);
        DEDICATED.insert(cpu, Ordering::Relaxed);
    }
    accounts()[domain].holds.store(true, Ordering::Relaxed);
    SETS.fetch_add(1, Ordering::Relaxed);
    let count = DEDICATED.load(Ordering::Relaxed).count() as u64;
    MOST_DEDICATED.fetch_max(count, Ordering::Relaxed);
}

/// Return tenant `domain`'s CPUs to the shared pool, and return them. The
/// caller holds the kernel lock.
#[cfg(feature = "serial-console")]
pub(crate) fn release(domain: usize) -> CpuMask {
    let cpus = members(domain as u16, DEDICATED.load(Ordering::Relaxed));
    accounts()[domain].holds.store(false, Ordering::Relaxed);
    for cpu in cpus.iter() {
        DEDICATED.remove(cpu, Ordering::Relaxed);
        OWNER[cpu].store(NO_DOMAIN, Ordering::Relaxed);
    }
    cpus
}

/// Count that AP `cpu` starts a task of domain `domain`: on a dedicated
/// CPU, of its tenant or of another domain; on a shared AP, of a tenant
/// confined elsewhere.
pub(crate) fn note_run(cpu: usize, domain: u16) {
    let owner = OWNER[cpu].load(Ordering::Relaxed);
    let set = set_of(domain);
    let counter = match (owner == NO_DOMAIN, owner == set) {
        (false, true) => &OWN_RUNS,
        (false, false) => &FOREIGN_RUNS,
        (true, false) => &ESCAPED_RUNS,
        (true, true) => return,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Count that AP `cpu` ends a slice of a task of domain `domain` that it
/// does not allow: one that kept running after its CPU changed owner. The
/// kernel calls lent tasks back before it changes an owner, so that their
/// slices end first.
pub(crate) fn note_end(cpu: usize, domain: u16) {
    let owner = OWNER[cpu].load(Ordering::Relaxed);
    let set = set_of(domain);
    if owner != set {
        let counter = if owner == NO_DOMAIN {
            &ESCAPED_RUNS
        } else {
            &FOREIGN_RUNS
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// Report the program's sets, if it had any.
#[cfg(feature = "serial-console")]
pub(crate) fn report(serial: &mut Serial) {
    let sets = SETS.load(Ordering::Relaxed);
    if sets == 0 {
        return;
    }
    writeln!(
        serial,
        "CPU sets: {sets} sets held at most {} CPUs; tasks started on their own dedicated CPUs {} times, ran on another domain's {} times, and ran on shared APs outside their set {} times.",
        MOST_DEDICATED.load(Ordering::Relaxed),
        OWN_RUNS.load(Ordering::Relaxed),
        FOREIGN_RUNS.load(Ordering::Relaxed),
        ESCAPED_RUNS.load(Ordering::Relaxed),
    )
    .unwrap();
}
