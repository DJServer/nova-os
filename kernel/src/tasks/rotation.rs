//! A BSP supervisor and the worker it selected, while other CPUs serve
//! loans. Own both address spaces by value. No reference into a task
//! page or the shared Runtime may survive admission.
use super::*;
use core::sync::atomic::{AtomicBool, Ordering};
use nova_abi::smp::SpinLock;

struct Member {
    slot: usize,
    id: u64,
    role: authority::Authority,
    space: Option<TaskAddressSpace>,
}

struct Pair {
    members: [Member; 2],
    program: Program,
    running: usize,
    initial: usize,
    waiting: x86::UserContext,
    turns: usize,
    admitted: u64,
    window_us: u64,
    #[cfg(feature = "dispatch-check")]
    ap_yields: u64,
}

// Scheduler owners publish or withdraw the pair after refreshing their
// object mappings. The BSP alone rotates it. Never take RUNTIME, TABLE
// or an allocator lock from inside the local switch.
static PAIR: SpinLock<Option<Pair>> = SpinLock::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

#[cfg(feature = "dispatch-check")]
pub(super) static SWITCHES: [core::sync::atomic::AtomicU64; 8] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 8];

/// Last action of a shared BSP selection. The supervisor is ready and
/// the selected worker already holds the BSP execution claim.
pub(super) fn admit(runtime: &mut Runtime, previous: usize, worker: usize) {
    if previous == children::PARENT_SLOT && runtime.tasks.sole_bsp_ready(previous) {
        assert_eq!(runtime.current(BOOTSTRAP_CPU_SLOT), Some(worker));
        publish(&mut runtime.tasks, runtime.program, worker, None);
    }
}

/// Under the AP settlement guard, after consuming a restart and before
/// queueing it. Only the BSP may accept the waiting continuation.
pub(super) fn offer_restart(
    tasks: &mut slots::Tasks,
    program: Program,
    worker: usize,
    context: &x86::UserContext,
) -> bool {
    !active()
        && queues_empty()
        && tasks.running_on_bsp(children::PARENT_SLOT)
        && publish(tasks, program, worker, Some(context))
}

#[inline(never)]
fn publish(
    tasks: &mut slots::Tasks,
    program: Program,
    worker: usize,
    restart: Option<&x86::UserContext>,
) -> bool {
    let previous = children::PARENT_SLOT;
    if worker < TASK_COUNT
        || !program.supervises_domains()
        || !tasks.any_lent()
        || slots::deferred_writes()
        || mailboxes::reply_ready()
        || !crate::cpusets::dedicated().is_empty()
        || cfg!(feature = "benchmark")
    {
        return false;
    }
    // The supervisor may yield its reservation voluntarily. A timer
    // must still prefer it while it has guaranteed time.
    let parent = tasks.space(previous).expect("live supervisor").cpu_domain();
    let child = tasks.space(worker).expect("live worker").cpu_domain();
    if parent != nova_abi::domains::SYSTEM as u16
        || !crate::cputime::ordinary_path(child)
        || !crate::cputime::can_renew(parent, true)
        || !crate::cputime::can_renew(child, true)
    {
        return false;
    }
    if restart.is_some() {
        let space = tasks.space(worker).expect("returned worker");
        assert!(space.execution_cpu().is_none() && space.resident_cpus().is_empty());
    }
    let id = tasks.task(worker).child.id().expect("selected worker");
    let initial = usize::from(restart.is_some());
    let waiting = match restart {
        Some(context) => *context,
        None => tasks.take_runnable(previous).expect("ready supervisor"),
    };
    let window_us = tasks.task_mut(worker).restarts.take_window_us();
    let mut detach = |slot, id| {
        let task = tasks.task_mut(slot);
        Member {
            slot,
            id,
            role: task.authority,
            space: task.space.take(),
        }
    };
    PAIR.with(|cell| {
        assert!(cell.is_none());
        *cell = Some(Pair {
            members: [detach(worker, id), detach(previous, 1)],
            program,
            running: initial,
            initial,
            waiting,
            turns: 0,
            // Never compare an AP timestamp against the BSP clock.
            admitted: if initial == 0 {
                crate::cputime::now()
            } else {
                0
            },
            window_us,
            #[cfg(feature = "dispatch-check")]
            ap_yields: crate::ap::loans::local_yields(),
        });
        #[cfg(feature = "dispatch-check")]
        SWITCHES[3].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "lock-profile")]
        if window_us > nova_abi::time::AP_QUANTUM_US {
            EXTENDED.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "lock-profile")]
        if initial == 1 {
            OFFERS[0].fetch_add(1, Ordering::Relaxed);
        }
        ACTIVE.store(true, Ordering::Release);
    });
    true
}

/// Writers that can touch either member reunite the pair first. No local switch is possible
/// between withdrawal and the next admission.
#[inline(never)]
pub(super) fn restore(runtime: &mut Runtime) {
    if !active() {
        return;
    }
    PAIR.with(|cell| {
        let pair = cell.as_mut().expect("published pair");
        let current = pair.members[pair.running].slot;
        let waiting = pair.members[1 - pair.running].slot;
        for member in &mut pair.members {
            let space = member.space.as_ref().expect("live member");
            let running = member.slot == current;
            assert_eq!(space.execution_cpu(), running.then_some(BOOTSTRAP_CPU_SLOT));
            assert_eq!(space.resident_cpus().contains(BOOTSTRAP_CPU_SLOT), running);
            let task = runtime.tasks.task_mut(member.slot);
            assert!(task.space.is_none());
            mem::swap(&mut task.space, &mut member.space);
        }
        runtime.current[BOOTSTRAP_CPU_SLOT] = Some(current as u16);
        if pair.initial == 1 && pair.turns != 0 {
            // The first committed switch consumed the restart. Until then
            // withdrawal must preserve BSP affinity on the shared queue.
            runtime.tasks.finish_restart(pair.members[0].slot);
        } else if pair.initial == 1 {
            #[cfg(feature = "lock-profile")]
            OFFERS[2].fetch_add(1, Ordering::Relaxed);
        }
        runtime.tasks.set_runnable(waiting, pair.waiting);
        *cell = None;
        ACTIVE.store(false, Ordering::Release);
    });
}

// Settlement publishes offers, BSP commits a first turn and scheduler
// writers withdraw unused offers. Read and reset only between programs.
#[cfg(feature = "lock-profile")]
pub(super) static OFFERS: [core::sync::atomic::AtomicU64; 3] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 3];
#[cfg(feature = "lock-profile")]
pub(super) static EXTENDED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "lock-profile")]
pub(super) static DECISIONS: [core::sync::atomic::AtomicU64; 6] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 6];

#[inline]
fn miss(_reason: usize) -> bool {
    #[cfg(feature = "lock-profile")]
    DECISIONS[_reason].fetch_add(1, Ordering::Relaxed);
    false
}

/// Called with IF masked. A racing withdrawal either observes the whole
/// switch or removes the pair before this CPU can inspect either member.
pub(super) fn switch(current: usize, context: &mut x86::UserContext, timer: bool) -> bool {
    #[cfg(feature = "lock-profile")]
    DECISIONS[0].fetch_add(1, Ordering::Relaxed);
    if !active() {
        return miss(1);
    }
    PAIR.with(|cell| {
        let Some(pair) = cell else { return miss(2) };
        let outgoing = &pair.members[pair.running];
        let incoming = &pair.members[1 - pair.running];
        assert_eq!(outgoing.slot, current);
        let cpu = BOOTSTRAP_CPU_SLOT;
        let old = outgoing.space.as_ref().expect("running space");
        let new = incoming.space.as_ref().expect("waiting space");
        let a = old.cpu_domain();
        let b = new.cpu_domain();
        if pair.initial == 1 && pair.admitted == 0 {
            pair.admitted = crate::cputime::now();
        }
        // The placement deadline is fixed at admission, even across yields.
        if !crate::cputime::placement_open(pair.admitted, pair.window_us) {
            return miss(3);
        }
        // AP settlement may now enqueue a BSP restart while both
        // members remain detached. Check both CPUs' shared bands.
        if !queues_empty()
            || slots::deferred_writes()
            || !crate::cputime::can_renew(a, true)
            || !crate::cputime::can_renew(b, true)
        {
            return miss(4);
        }
        if timer {
            old.charge_running(cpu);
            if !crate::cputime::can_renew(b, true) {
                return miss(4);
            }
            if crate::cputime::entitled(a)
                || (!crate::cputime::entitled(b) && crate::cputime::runs_before(a, b))
            {
                // The current owner wins the same comparison as shared
                // selection. Keep its frame, claim and deadline untouched.
                #[cfg(feature = "dispatch-check")]
                attempts::verify(cpu);
                #[cfg(feature = "lock-profile")]
                DECISIONS[5].fetch_add(1, Ordering::Relaxed);
                return true;
            }
        }
        let root = new.root();
        assert_ne!(root, old.root());
        assert_eq!(old.execution_cpu(), Some(cpu));
        assert!(old.resident_cpus().contains(cpu));
        let boundary = crate::cputime::now();
        assert!(new.claim_at(cpu, boundary));
        assert!(new.pin_on(cpu));
        // SAFETY: The trap checked the outgoing root. The pair owns both
        // spaces, the incoming pin is live, IF is clear, and both roots
        // preserve the supervisor stack with PCID and global pages off.
        unsafe { x86::switch_root(root) };
        BSP_TRAP.with(|entry| *entry = Some((incoming.slot, root, pair.program, incoming.role)));
        // SAFETY: MOV CR3 flushed the outgoing translations on this BSP.
        assert!(unsafe { old.unpin_after_switch(cpu) });
        assert!(old.release_at(cpu, boundary));
        if !timer {
            context.set_value(incoming.id);
        }
        mem::swap(context, &mut pair.waiting);
        pair.running = 1 - pair.running;
        pair.turns += 1;
        #[cfg(feature = "dispatch-check")]
        {
            attempts::verify(cpu);
            #[cfg(feature = "lock-profile")]
            if pair.initial == 1 && pair.turns == 1 {
                OFFERS[1].fetch_add(1, Ordering::Relaxed);
            }
            // Separate first, second and subsequent turns per admission.
            SWITCHES[3 + pair.turns.min(3)].fetch_add(1, Ordering::Relaxed);
            let now = crate::ap::loans::local_yields();
            if now != pair.ap_yields {
                SWITCHES[2].fetch_add(1, Ordering::Relaxed);
                pair.ap_yields = now;
            }
            SWITCHES[usize::from(timer)].fetch_add(1, Ordering::Relaxed);
        }
        true
    })
}

/// The shared guard freezes membership, but not which member runs.
/// Snapshot both pins under PAIR without holding it for the queue scan.
pub(super) fn inspect(runtime: &Runtime) -> Result<bool, &'static str> {
    if !active() {
        return Ok(false);
    }
    PAIR.with(|cell| {
        let pair = cell.as_ref().ok_or("missing BSP pair")?;
        let cpu = BOOTSTRAP_CPU_SLOT;
        if runtime.current(cpu) != Some(pair.members[pair.initial].slot)
            || pair.members[0].slot < TASK_COUNT
            || pair.members[1].slot != children::PARENT_SLOT
            || !pair.waiting.is_user()
            || pair.running != (pair.initial ^ (pair.turns % 2))
        {
            return Err("invalid BSP rotation");
        }
        for (index, member) in pair.members.iter().enumerate() {
            let record = runtime.tasks.get(member.slot).ok_or("retired BSP member")?;
            if record.space.is_some() || runtime.tasks.is_runnable(member.slot) {
                return Err("duplicate BSP ownership");
            }
            let space = member.space.as_ref().ok_or("missing BSP space")?;
            let owner = (index == pair.running).then_some(cpu);
            if space.execution_cpu() != owner || space.resident_cpus().iter().ne(owner) {
                return Err("BSP execution and root pins disagree");
            }
        }
        #[cfg(feature = "dispatch-check")]
        INSPECTIONS.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    })
}

#[cfg(feature = "dispatch-check")]
pub(super) static INSPECTIONS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

// The BSP alone writes the counters with IF masked. A nested idle
// wait may reset attempts::BASELINE, so retain our own entry sample.
#[cfg(feature = "lock-profile")]
pub(super) static PATHS: [core::sync::atomic::AtomicU64; 6] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 6];

#[cfg(feature = "lock-profile")]
pub(super) struct Dispatch {
    start: u64,
    offset: usize,
}

#[cfg(feature = "lock-profile")]
impl Dispatch {
    pub(super) fn begin(timer: bool) -> Self {
        attempts::verify(BOOTSTRAP_CPU_SLOT);
        Self {
            start: attempts::ATTEMPTS[BOOTSTRAP_CPU_SLOT].load(Ordering::Relaxed),
            offset: usize::from(timer) * 3,
        }
    }
}

#[cfg(feature = "lock-profile")]
impl Drop for Dispatch {
    fn drop(&mut self) {
        let n = attempts::ATTEMPTS[BOOTSTRAP_CPU_SLOT].load(Ordering::Relaxed) - self.start;
        PATHS[self.offset + usize::from(n != 0)].fetch_add(1, Ordering::Relaxed);
        PATHS[self.offset + 2].fetch_add(n, Ordering::Relaxed);
    }
}
