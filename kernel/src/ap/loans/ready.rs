//! Per-task execution records for APs. A queue unlink transfers exclusive
//! ownership. Neither the AP nor recall reads a context while it is linked.
use super::*;
use nova_abi::{objects::MAX_TASKS, smp::CpuQueues};

const BASE: u64 = crate::paging::AP_STACK_ADDRESS + (1 << 30);
const _: () = assert!(
    super::super::STACK_SLOT_BYTES * (MAX_CPUS - 1) < 1 << 30
        && RECORDS + MAX_TASKS < u16::MAX as usize
);
const QUEUED: u8 = 5;
static POOL: AtomicPtr<Loan> = AtomicPtr::new(core::ptr::null_mut());
static READY: CpuQueues<MAX_TASKS> = CpuQueues::new();
static POLICY_RECALLS: AtomicU64 = AtomicU64::new(0);
static SWITCHES: AtomicU64 = AtomicU64::new(0);
// Only the owning AP changes this bit with IRQs masked. A fresh start
// from the AP loop, never a direct switch, permits one competing yield.
static OBSERVED: [nova_abi::smp::OwnerSample; MAX_CPUS] =
    [const { nova_abi::smp::OwnerSample::empty() }; MAX_CPUS];
static RELAY: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
#[cfg(feature = "lock-profile")]
static RELAYS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

#[cfg(feature = "lock-profile")]
pub(super) fn relays() -> u64 {
    RELAYS.iter().map(|n| n.load(Ordering::Relaxed)).sum()
}

#[cfg(feature = "lock-profile")]
static REMOTE: [[AtomicU64; 2]; MAX_CPUS] = [const { [const { AtomicU64::new(0) }; 2] }; MAX_CPUS];

#[cfg(feature = "lock-profile")]
pub(super) fn remote() -> [u64; 2] {
    core::array::from_fn(|i| {
        REMOTE
            .iter()
            .map(|row| row[i].load(Ordering::Relaxed))
            .sum()
    })
}

// Only the departing AP writes its row with interrupts masked. Sum
// after program quiescence. Track the same timer through each gate.
#[cfg(feature = "lock-profile")]
static TIMER_PATH: [[AtomicU64; 6]; MAX_CPUS] =
    [const { [const { AtomicU64::new(0) }; 6] }; MAX_CPUS];

#[cfg(feature = "lock-profile")]
pub(crate) fn timer_path() -> [u64; 6] {
    core::array::from_fn(|i| {
        TIMER_PATH
            .iter()
            .map(|row| row[i].load(Ordering::Relaxed))
            .sum()
    })
}

pub(super) fn started(cpu: usize, handoff: Option<Handoff>) {
    if handoff.is_none() {
        RELAY[cpu].store(true, Ordering::Relaxed);
    } else {
        note_switch();
        #[cfg(feature = "lock-profile")]
        if let Some(Handoff::Remote { timer }) = handoff {
            REMOTE[cpu][usize::from(timer)].fetch_add(1, Ordering::Relaxed);
        }
        if matches!(handoff, Some(Handoff::Relay)) {
            assert!(RELAY[cpu].swap(false, Ordering::Relaxed));
            #[cfg(feature = "lock-profile")]
            RELAYS[cpu].fetch_add(1, Ordering::Relaxed);
        }
    }
}

// One stopped local context can await settlement per AP. An earlier recall
// can already have reclaimed it by the time the runtime ticket arrives.
static STOPPED: [AtomicU16; MAX_CPUS] = [const { AtomicU16::new(0) }; MAX_CPUS];

pub(crate) fn pages(tasks: usize) -> impl Iterator<Item = u64> {
    (BASE..BASE + (tasks * size_of::<Loan>()) as u64).step_by(super::super::PAGE)
}

/// # Safety
/// Once on the BSP before AP release. The shared supervisor mappings
/// cover pages(layout.tasks()) permanently and are exclusively owned.
pub(in crate::ap) unsafe fn initialize() {
    let ptr = BASE as *mut Loan;
    assert!(POOL.load(Ordering::Relaxed).is_null());
    for i in 0..crate::paging::object_layout().tasks() {
        // SAFETY: Each element fits the reserved, page-aligned range.
        unsafe { ptr.add(i).write(Loan::new()) };
    }
    POOL.store(ptr, Ordering::Release);
}

pub(super) fn record_for(slot: usize) -> &'static Loan {
    assert!(slot < crate::paging::object_layout().tasks());
    let ptr = POOL.load(Ordering::Acquire);
    assert!(!ptr.is_null());
    // SAFETY: Publication covers every element up to the runtime capacity.
    // The queue and loan state protect all subsequent mutations.
    unsafe { &*ptr.add(slot) }
}

pub(super) fn reset() {
    assert!(!READY.has_work());
    if !POOL.load(Ordering::Acquire).is_null() {
        assert!(
            (0..crate::paging::object_layout().tasks())
                .all(|i| record_for(i).state.load(Ordering::Acquire) == FREE)
        );
    }
    // Teardown can reclaim a stopped loan before its AP gets its
    // settlement ticket. No notice from that program remains relevant.
    for sample in &OBSERVED {
        sample.reset();
    }
    for notice in &STOPPED {
        notice.store(0, Ordering::Relaxed);
    }
    #[cfg(feature = "lock-profile")]
    for n in RELAYS
        .iter()
        .chain(REMOTE.iter().flatten())
        .chain(TIMER_PATH.iter().flatten())
    {
        n.store(0, Ordering::Relaxed);
    }
    SWITCHES.store(0, Ordering::Relaxed);
    POLICY_RECALLS.store(0, Ordering::Relaxed);
}
#[cfg(feature = "serial-console")]
pub(crate) fn recall_for_policy() {
    POLICY_RECALLS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "serial-console")]
pub(super) fn policy_recalls() -> u64 {
    POLICY_RECALLS.load(Ordering::Relaxed)
}

#[cfg(feature = "serial-console")]
pub(super) fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}
pub(super) fn note_switch() {
    SWITCHES.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn local_work() -> bool {
    READY.has_work()
}

pub(crate) fn has_local(cpu: usize) -> bool {
    READY.queued_cpus().contains(cpu)
}
// Only a completed voluntary yield admits non-default weights.
// A timer sends CPU-bound workers back to cross-CPU selection.
pub(crate) fn can_admit(domain: u16, yielded: bool) -> bool {
    crate::cputime::local_policy(domain).admit(yielded)
}
pub(super) fn stop(cpu: usize) {
    let id = CURRENT[cpu].load(Ordering::Relaxed);
    if usize::from(id) >= RECORDS {
        assert_eq!(STOPPED[cpu].swap(id, Ordering::Relaxed), 0);
    }
}
pub(crate) fn stopped(cpu: usize) -> Option<usize> {
    let id = STOPPED[cpu].swap(0, Ordering::Relaxed);
    (id != 0).then_some(usize::from(id))
}

// The runtime admits an unlinked OFFERED record. Its AP requeues a
// RUNNING record only after switching roots. Never access it after push.
pub(crate) fn publish_local(cpu: usize, slot: usize) {
    super::LOCAL_PUBLICATIONS.fetch_add(1, Ordering::Relaxed);
    enqueue(cpu, slot, crate::paging::was_preempted(slot));
}

fn enqueue(cpu: usize, slot: usize, timer: bool) {
    record_for(slot).state.store(QUEUED, Ordering::Release);
    if timer {
        READY.push_preempted(cpu, slot);
    } else {
        READY.push(cpu, slot);
    }
}

fn unlinked(slot: usize, state: u8) -> &'static Loan {
    let loan = record_for(slot);
    assert_eq!(loan.state.swap(state, Ordering::AcqRel), QUEUED);
    loan
}
pub(super) fn withdraw(slot: usize) -> bool {
    if READY.remove(slot).is_none() {
        return false;
    }
    unlinked(slot, FREE);
    true
}

// The runtime may take work from a peer after ordinary placement found
// nothing. Only the successful unlinker can change QUEUED to RETURNED.
pub(crate) fn steal_local(cpu: usize) -> Option<usize> {
    let peers = crate::cpusets::peers(cpu, READY.queued_cpus());
    for victim in peers.iter() {
        if victim != cpu
            && READY.len(victim) > 1
            && let Some(slot) = READY.pop(victim)
        {
            unlinked(slot, RETURNED);
            super::LOCAL_STOLEN.fetch_add(1, Ordering::Relaxed);
            return Some(RECORDS + slot);
        }
    }
    None
}
// RUNTIME keeps the domains live until after the comparison. Only
// the serving AP can dequeue the winner outside the runtime.
pub(crate) fn runs_before(cpu: usize, other: u16) -> bool {
    let domain = |slot| record_for(slot).payer.load(Ordering::Relaxed);
    READY
        .best(cpu, nova_abi::smp::ORDINARY_WINDOW, |a, b| {
            crate::cputime::runs_before(domain(a), domain(b))
        })
        .is_some_and(|best| crate::cputime::runs_before(domain(best), other))
}

pub(super) fn claim(cpu: usize, outgoing: Option<usize>) -> Option<&'static Loan> {
    let domain = |slot| record_for(slot).payer.load(Ordering::Relaxed);
    let slot = READY.pop_best(
        cpu,
        nova_abi::smp::ORDINARY_WINDOW,
        |a, b| crate::cputime::runs_before(domain(a), domain(b)),
        |slot| outgoing == Some(slot),
    )?;
    CURRENT[cpu].store((RECORDS + slot) as u16, Ordering::Relaxed);
    Some(unlinked(slot, RUNNING))
}

/// # Safety
/// The owning AP stopped this slice and returned to the bootstrap stack.
/// The pin and claim are released. No caller accesses the context again.
pub(super) unsafe fn depart(cpu: usize, id: usize, root: u64, timer: bool) {
    let loan = record(id);
    let payer = loan.payer.load(Ordering::Relaxed);
    if !(timer || loan.yielded.load(Ordering::Relaxed))
        || loan.wanted.load(Ordering::Acquire)
        || !can_admit(payer, !timer)
        || !crate::cputime::can_renew(payer, true)
        || crate::tasks::guaranteed_work()
    {
        stop(cpu);
        loan.state.store(RETURNED, Ordering::Release);
        return;
    }
    enqueue(cpu, id - RECORDS, timer);
    use nova_abi::smp::ApPlacement;
    let placement = crate::tasks::placement_pressure(cpu);
    #[cfg(feature = "lock-profile")]
    if timer {
        let index = match placement {
            ApPlacement::Empty => 0,
            ApPlacement::Shared => 1,
            ApPlacement::Remote(_) => 2,
        };
        TIMER_PATH[cpu][index].fetch_add(1, Ordering::Relaxed);
    }
    let pressure = OBSERVED[cpu].observe(placement, |owner| OWN[owner].load(Ordering::Relaxed));
    #[cfg(feature = "lock-profile")]
    let remote_timer = timer && matches!(pressure, ApPlacement::Remote(_));
    #[cfg(feature = "lock-profile")]
    if remote_timer {
        TIMER_PATH[cpu][3].fetch_add(1, Ordering::Relaxed);
    }
    let competing = pressure != ApPlacement::Empty;
    if !pressure.local_turn(timer, RELAY[cpu].load(Ordering::Relaxed), || {
        BSP_IDLE.load(Ordering::SeqCst) || !idle_cpus().is_empty()
    }) {
        return;
    }
    #[cfg(feature = "lock-profile")]
    if remote_timer {
        TIMER_PATH[cpu][4].fetch_add(1, Ordering::Relaxed);
    }
    // If recall or steal removed the peer, leave the outgoing slot linked.
    if let Some(next) = claim(cpu, competing.then_some(id - RECORDS)) {
        #[cfg(feature = "lock-profile")]
        if remote_timer {
            TIMER_PATH[cpu][5].fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: The queue transferred ownership to this AP, still
        // on the bootstrap root with interrupts masked.
        unsafe {
            run_claimed(
                cpu,
                root,
                &super::super::this_apic(),
                next,
                Some(match pressure {
                    ApPlacement::Shared => Handoff::Relay,
                    ApPlacement::Remote(_) => Handoff::Remote { timer },
                    ApPlacement::Empty => Handoff::Switch {
                        reused: true,
                        timer,
                    },
                }),
            )
        };
    }
}
