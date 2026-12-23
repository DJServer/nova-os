//! Local BSP supervisor and bounded queue of ordinary workers.
//! Own address spaces by value. No reference into a task
//! page or the shared Runtime may survive admission.
use super::*;
use core::sync::atomic::{AtomicBool, Ordering};
use nova_abi::smp::{LocalFifo, SpinLock};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    None,
    Primary,
    Queued,
    Consumed,
}

struct Member {
    ordinal: usize,
    restart: Restart,
    slot: usize,
    id: u64,
    role: authority::Authority,
    space: Option<TaskAddressSpace>,
}

impl Member {
    fn payer(&self) -> u16 {
        self.space.as_ref().expect("live worker").cpu_domain()
    }
}

struct Queued {
    member: Member,
    frame: x86::UserContext,
}

const _: () = assert!(crate::ap::loans::LANES <= u8::BITS as usize);
type Backlog = LocalFifo<Queued, { crate::ap::loans::LANES - 1 }>;

struct Pair {
    frozen: usize,
    program: Program,
    running: usize,
    initial: usize,
    waiting: x86::UserContext,
    turns: usize,
    peer_turns: usize,
    mixed: bool,
    workers_only: bool,
    admitted: u64,
    window_us: u64,
    service: nova_abi::time::ServiceTurns,
    #[cfg(feature = "dispatch-check")]
    ap_yields: u64,
    #[cfg(feature = "lock-profile")]
    last_return: bool,
}

// Scheduler owners publish or withdraw the pair after refreshing their
// object mappings. The BSP alone rotates it. Never take RUNTIME, TABLE
// or an allocator lock from inside the local switch.
// Never materialize an aggregate of two address spaces on an AP stack.
// Only the metadata is optional. Inactive slots contain no address space.
struct Local {
    pair: Option<Pair>,
    head: [Member; 2],
    queue: Backlog,
}

static PAIR: SpinLock<Local> = SpinLock::new(Local {
    pair: None,
    head: [const {
        Member {
            ordinal: 0,
            restart: Restart::None,
            slot: 0,
            id: 0,
            role: authority::Authority::NONE,
            space: None,
        }
    }; 2],
    queue: Backlog::empty(),
});
static ACTIVE: AtomicBool = AtomicBool::new(false);

// BSP-only advisory bit. Clear at every worker entry, including
// selection via shared admission. AP publication starts on the parent.
static USED_SERVICE: AtomicBool = AtomicBool::new(false);

pub(super) fn note_service(slot: usize) {
    if slot >= TASK_COUNT && active() {
        USED_SERVICE.store(true, Ordering::Relaxed);
    }
}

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
    if worker < TASK_COUNT || !slots::Tasks::bsp_competition().permits(false) {
        return false;
    }
    if !active() {
        return tasks.running_on_bsp(children::PARENT_SLOT)
            && publish(tasks, program, worker, Some(context));
    }
    // The AP owns only the consumed return. PAIR serializes append
    // against the BSP's head rotation. No shared queue is touched inside.
    let space = tasks.space(worker).expect("returned task");
    assert!(space.execution_cpu().is_none() && space.resident_cpus().is_empty());
    let payer = space.cpu_domain();
    if !crate::cputime::ordinary_path(payer) || !crate::cputime::can_renew(payer, true) {
        return false;
    }
    let id = tasks.task(worker).child.id().expect("live child");
    PAIR.with(
        |Local {
             pair: cell,
             head,
             queue,
         }| {
            let pair = cell.as_mut().expect("stable membership");
            if pair.workers_only || pair.program != program {
                return false;
            }
            let ordinal = queue.items().len() + 1;
            let accepted = queue.push_with(|| {
                let task = tasks.task_mut(worker);
                Queued {
                    member: Member {
                        ordinal,
                        slot: worker,
                        id,
                        role: task.authority,
                        space: task.space.take(),
                        restart: Restart::Queued,
                    },
                    frame: *context,
                }
            });
            if accepted {
                pair.mixed |= head[0].payer() != payer;
                pair.service = Default::default();
                #[cfg(feature = "lock-profile")]
                BACKLOG[0].fetch_add(1, Ordering::Relaxed);
            }
            accepted
        },
    )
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
        // An AP restart already belongs on the BSP. Its eligibility
        // cannot depend on an unrelated loan surviving collection.
        || (restart.is_none() && !tasks.any_lent())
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
    let initial = usize::from(restart.is_some());
    let waiting = match restart {
        Some(context) => *context,
        None => tasks.take_runnable(previous).expect("ready supervisor"),
    };
    let window_us = tasks.task_mut(worker).restarts.take_window_us();
    install(
        tasks,
        program,
        [worker, previous],
        waiting,
        initial,
        window_us,
    );
    true
}

/// One extra candidate from the existing steal policy, while RUNTIME
/// still stabilizes placement and no AP is waiting for work.
pub(super) fn admit_workers(runtime: &mut Runtime, worker: usize) {
    if worker < TASK_COUNT
        || !runtime.program.supervises_domains()
        || cfg!(feature = "benchmark")
        || !crate::cpusets::dedicated().is_empty()
        || slots::Tasks::bsp_competition() != nova_abi::smp::BspCompetition::Remote
    {
        return;
    }
    let tasks = &mut runtime.tasks;
    let eligible = |space: &TaskAddressSpace| {
        let payer = space.cpu_domain();
        crate::cputime::unreserved_path(payer) && crate::cputime::can_renew(payer, true)
    };
    if !eligible(tasks.space(worker).expect("running worker")) {
        return;
    }
    let Some((other, waiting)) = tasks.steal_for_bsp() else {
        return;
    };
    let space = tasks.space(other).expect("queued worker");
    if other < TASK_COUNT || !eligible(space) || !crate::ap::loans::idle_cpus().is_empty() {
        tasks.set_runnable(other, waiting);
        return;
    }
    assert!(space.execution_cpu().is_none() && space.resident_cpus().is_empty());
    let slots = [worker, other];
    install(
        tasks,
        runtime.program,
        slots,
        waiting,
        0,
        nova_abi::time::AP_QUANTUM_US,
    );
}

#[inline(never)]
fn install(
    tasks: &mut slots::Tasks,
    program: Program,
    [worker, previous]: [usize; 2],
    waiting: x86::UserContext,
    initial: usize,
    window_us: u64,
) {
    let workers_only = previous >= TASK_COUNT;
    let id = tasks.task(worker).child.id().expect("live worker");
    let other = if workers_only {
        tasks.task(previous).child.id().expect("live peer")
    } else {
        1
    };
    #[cfg(feature = "lock-profile")]
    let last_return = initial == 1 && !tasks.any_lent();
    PAIR.with(
        |Local {
             pair: cell,
             head,
             queue,
         }| {
            assert!(cell.is_none() && queue.items().len() == 0);
            for (member, (slot, identity)) in head.iter_mut().zip([(worker, id), (previous, other)])
            {
                let task = tasks.task_mut(slot);
                assert!(member.space.is_none() && task.space.is_some());
                member.ordinal = 0;
                member.slot = slot;
                member.id = identity;
                member.role = task.authority;
                member.restart = if initial == 1 && slot == worker {
                    Restart::Primary
                } else {
                    Restart::None
                };
                mem::swap(&mut member.space, &mut task.space);
            }
            *cell = Some(Pair {
                frozen: [worker, previous][initial],
                program,
                running: initial,
                initial,
                waiting,
                turns: 0,
                peer_turns: 0,
                mixed: false,
                workers_only,
                // Never compare an AP timestamp against the BSP clock.
                admitted: if initial == 0 {
                    crate::cputime::now()
                } else {
                    0
                },
                window_us,
                service: nova_abi::time::ServiceTurns::default(),
                #[cfg(feature = "dispatch-check")]
                ap_yields: crate::ap::loans::local_yields(),
                #[cfg(feature = "lock-profile")]
                last_return,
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
                if last_return {
                    LAST_RETURN[0].fetch_add(1, Ordering::Relaxed);
                }
            }
            if initial == 0 {
                USED_SERVICE.store(false, Ordering::Relaxed);
            }
            ACTIVE.store(true, Ordering::Release);
        },
    );
}

/// Writers that can touch either member reunite the pair first. No local switch is possible
/// between withdrawal and the next admission.
#[inline]
pub(super) fn restore(runtime: &mut Runtime) {
    if active() {
        restore_active(runtime);
    }
}

// An AP may enter here on its interrupt stack. Keep both the inactive
// branch and the active drain free of temporary Queued values.
#[inline(never)]
fn restore_active(runtime: &mut Runtime) {
    PAIR.with(
        |Local {
             pair: cell,
             head,
             queue,
         }| {
            let pair = cell.as_mut().expect("published pair");
            #[cfg(feature = "lock-profile")]
            if pair.last_return && pair.turns == 0 {
                LAST_RETURN[2].fetch_add(1, Ordering::Relaxed);
            }
            let current = head[pair.running].slot;
            let waiting = head[1 - pair.running].slot;
            for member in head {
                restore_member(runtime, member, current);
            }
            runtime.current[BOOTSTRAP_CPU_SLOT] = Some(current as u16);
            runtime.tasks.set_runnable(waiting, pair.waiting);
            queue.drain_in_place(|extra| {
                restore_member(runtime, &mut extra.member, current);
                runtime.tasks.set_runnable(extra.member.slot, extra.frame);
            });
            *cell = None;
            ACTIVE.store(false, Ordering::Release);
        },
    );
}

fn restore_member(runtime: &mut Runtime, member: &mut Member, current: usize) {
    let space = member.space.as_ref().expect("live member");
    let running = member.slot == current;
    assert_eq!(space.execution_cpu(), running.then_some(BOOTSTRAP_CPU_SLOT));
    assert!(
        space
            .resident_cpus()
            .iter()
            .eq(running.then_some(BOOTSTRAP_CPU_SLOT))
    );
    let task = runtime.tasks.task_mut(member.slot);
    assert!(task.space.is_none());
    mem::swap(&mut task.space, &mut member.space);
    match member.restart {
        Restart::Consumed => runtime.tasks.finish_restart(member.slot),
        Restart::Queued | Restart::Primary => {
            assert!(!running);
            #[cfg(feature = "lock-profile")]
            {
                let counters = if member.restart == Restart::Primary {
                    &OFFERS[..]
                } else {
                    &BACKLOG[..]
                };
                counters[2].fetch_add(1, Ordering::Relaxed);
            }
        }
        Restart::None => {}
    }
}

#[cfg(feature = "lock-profile")]
pub(super) static IPC_RETAINED: [core::sync::atomic::AtomicU64; 2] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 2];
#[cfg(feature = "lock-profile")]
pub(super) static BACKLOG: [core::sync::atomic::AtomicU64; 5] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 5];

// Settlement publishes offers, BSP commits a first turn and scheduler
// writers withdraw unused offers. Read and reset only between programs.
#[cfg(feature = "lock-profile")]
pub(super) static PEERS: [core::sync::atomic::AtomicU64; 2] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 2];
#[cfg(feature = "lock-profile")]
pub(super) static REMOTE: [core::sync::atomic::AtomicU64; 2] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 2];
#[cfg(feature = "lock-profile")]
pub(super) static MIXED_PAYERS: [core::sync::atomic::AtomicU64; 3] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 3];
#[cfg(feature = "lock-profile")]
pub(super) static LAST_RETURN: [core::sync::atomic::AtomicU64; 3] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 3];
#[cfg(feature = "lock-profile")]
pub(super) static OFFERS: [core::sync::atomic::AtomicU64; 3] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 3];
#[cfg(feature = "lock-profile")]
pub(super) static FIFO_RENEWED: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "lock-profile")]
pub(super) static RENEWED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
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
    PAIR.with(
        |Local {
             pair: cell,
             head,
             queue,
         }| {
            let Some(pair) = cell else { return miss(2) };
            // An initial offer owns the first worker turn. Thereafter
            // compare sibling subtree usage before selecting a worker.
            let parent = pair.running == 1;
            let priority = if pair.mixed && parent && pair.turns != 0 {
                queue
                    .prefer(|x, y| crate::cputime::runs_before(x.member.payer(), y.member.payer()))
                    .is_some_and(|q| crate::cputime::runs_before(q.member.payer(), head[0].payer()))
            } else {
                false
            };
            let outgoing = &head[pair.running];
            let incoming = if priority {
                &queue.items().next().expect("preferred worker").member
            } else {
                &head[1 - pair.running]
            };
            assert_eq!(outgoing.slot, current);
            let cpu = BOOTSTRAP_CPU_SLOT;
            let old = outgoing.space.as_ref().expect("running space");
            let new = incoming.space.as_ref().expect("waiting space");
            let a = old.cpu_domain();
            let b = new.cpu_domain();
            let now = crate::cputime::now();
            if now == 0 {
                return miss(3);
            }
            if pair.initial == 1 && pair.admitted == 0 {
                pair.admitted = now;
            }
            let Some(elapsed) = now.checked_sub(pair.admitted) else {
                return miss(3);
            };
            let window = crate::cputime::placement_cycles(pair.window_us);
            let expired = elapsed >= window;
            if pair.workers_only && (expired || !crate::ap::loans::idle_cpus().is_empty()) {
                return miss(if expired { 3 } else { 4 });
            }
            if expired
                && !pair.service.reconsider(
                    1 + queue.items().len(),
                    pair.window_us,
                    elapsed,
                    window,
                )
            {
                return miss(3);
            }
            // A busy AP can drain its own ordinary queue. Never extend
            // placement across such pressure or defer an idle AP refill.
            let competition = slots::Tasks::bsp_competition();
            if !competition.permits(expired)
                || !crate::cputime::can_renew(a, true)
                || !crate::cputime::can_renew(b, true)
            {
                return miss(4);
            }
            if expired {
                pair.admitted = now;
                #[cfg(feature = "lock-profile")]
                {
                    RENEWED.fetch_add(1, Ordering::Relaxed);
                    if queue.items().len() != 0 {
                        FIFO_RENEWED.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let mut peer = false;
            if timer {
                old.charge_running(cpu);
                if !crate::cputime::can_renew(b, true) {
                    return miss(4);
                }
                if !parent && pair.mixed {
                    queue.prefer(|x, y| {
                        crate::cputime::runs_before(x.member.payer(), y.member.payer())
                    });
                }
                let entitled = crate::cputime::entitled(b);
                // A worker may yield the timer directly to a lighter
                // sibling. The supervisor wins ties with a waiting peer.
                if !parent
                    && !entitled
                    && let Some(q) = queue.items().next()
                {
                    let contender = q.member.payer();
                    peer = crate::cputime::runs_before(contender, b)
                        && !crate::cputime::runs_before(a, contender);
                }
                if !peer
                    && (crate::cputime::entitled(a)
                        || (!entitled && crate::cputime::runs_before(a, b)))
                {
                    #[cfg(feature = "dispatch-check")]
                    attempts::verify(cpu);
                    #[cfg(feature = "lock-profile")]
                    DECISIONS[5].fetch_add(1, Ordering::Relaxed);
                    return true;
                }
            }
            let incoming = if peer || priority {
                &queue.items().next().expect("waiting peer").member
            } else {
                &head[1 - pair.running]
            };
            let new = incoming.space.as_ref().expect("incoming space");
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
            BSP_TRAP
                .with(|entry| *entry = Some((incoming.slot, root, pair.program, incoming.role)));
            // SAFETY: MOV CR3 flushed the outgoing translations on this BSP.
            assert!(unsafe { old.unpin_after_switch(cpu) });
            assert!(old.release_at(cpu, boundary));
            if !timer {
                context.set_value(incoming.id);
            }
            if priority {
                // The parent was running. Both waiting records are now
                // private to PAIR. Move the selected frame with its space.
                let first = queue.front_mut().expect("preferred worker");
                mem::swap(&mut first.member, &mut head[0]);
                mem::swap(&mut first.frame, &mut pair.waiting);
                #[cfg(feature = "lock-profile")]
                BACKLOG[3].fetch_add(1, Ordering::Relaxed);
            }
            if peer {
                pair.peer_turns += 1;
                #[cfg(feature = "lock-profile")]
                BACKLOG[4].fetch_add(1, Ordering::Relaxed);
            } else {
                mem::swap(context, &mut pair.waiting);
            }
            if pair.running == 0 {
                pair.service
                    .complete(head[0].ordinal, USED_SERVICE.load(Ordering::Relaxed));
                if let Some(mut next) = queue.pop() {
                    // Only rotate after unpinning. For a peer switch the
                    // supervisor stays parked and its saved frame is untouched.
                    mem::swap(&mut next.member, &mut head[0]);
                    let outgoing_frame = if peer { context } else { &mut pair.waiting };
                    mem::swap(&mut next.frame, outgoing_frame);
                    assert!(queue.push_with(|| next));
                    #[cfg(feature = "lock-profile")]
                    BACKLOG[3].fetch_add(1, Ordering::Relaxed);
                }
            }
            if !peer {
                pair.running = 1 - pair.running;
            }
            if pair.running == 0 {
                USED_SERVICE.store(false, Ordering::Relaxed);
                let restart = &mut head[0].restart;
                if matches!(restart, Restart::Primary | Restart::Queued) {
                    #[cfg(feature = "lock-profile")]
                    if *restart == Restart::Queued {
                        BACKLOG[1].fetch_add(1, Ordering::Relaxed);
                    }
                    *restart = Restart::Consumed;
                }
            }
            pair.turns += 1;
            #[cfg(feature = "dispatch-check")]
            {
                attempts::verify(cpu);
                #[cfg(feature = "lock-profile")]
                if pair.workers_only {
                    PEERS[usize::from(timer)].fetch_add(1, Ordering::Relaxed);
                }
                #[cfg(feature = "lock-profile")]
                if competition == nova_abi::smp::BspCompetition::Remote {
                    REMOTE[usize::from(timer)].fetch_add(1, Ordering::Relaxed);
                }
                #[cfg(feature = "lock-profile")]
                if pair.mixed {
                    MIXED_PAYERS[usize::from(timer)].fetch_add(1, Ordering::Relaxed);
                    if priority {
                        MIXED_PAYERS[2].fetch_add(1, Ordering::Relaxed);
                    }
                }
                #[cfg(feature = "lock-profile")]
                if pair.initial == 1 && pair.turns == 1 {
                    OFFERS[1].fetch_add(1, Ordering::Relaxed);
                    if pair.last_return {
                        LAST_RETURN[1].fetch_add(1, Ordering::Relaxed);
                    }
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
        },
    )
}

/// The shared guard freezes membership, but not which member runs.
/// Snapshot all pins under PAIR without holding it for the queue scan.
pub(super) fn inspect(runtime: &Runtime) -> Result<usize, &'static str> {
    if !active() {
        return Ok(0);
    }
    PAIR.with(
        |Local {
             pair: cell,
             head,
             queue,
         }| {
            let pair = cell.as_ref().ok_or("missing BSP pair")?;
            let cpu = BOOTSTRAP_CPU_SLOT;
            if runtime.current(cpu) != Some(pair.frozen)
                || head[0].slot < TASK_COUNT
                || (if pair.workers_only {
                    head[1].slot < TASK_COUNT || queue.items().len() != 0 || pair.initial != 0
                } else {
                    head[1].slot != children::PARENT_SLOT
                })
                || !pair.waiting.is_user()
                || pair.running != (pair.initial ^ ((pair.turns - pair.peer_turns) % 2))
            {
                return Err("invalid BSP rotation");
            }
            let members = || head.iter().chain(queue.items().map(|q| &q.member));
            if !members().any(|m| m.slot == pair.frozen)
                || !queue.items().all(|q| q.frame.is_user())
            {
                return Err("missing original member or queued continuation");
            }
            let mut ordinals = 0u16;
            for (index, member) in members().enumerate() {
                if index != 1 {
                    if member.ordinal > queue.items().len() || ordinals & (1 << member.ordinal) != 0
                    {
                        return Err("duplicate or out-of-range worker ordinal");
                    }
                    ordinals |= 1 << member.ordinal;
                }
                if members().take(index).any(|m| m.slot == member.slot) {
                    return Err("duplicate BSP queue member");
                }
                let record = runtime.tasks.get(member.slot).ok_or("retired BSP member")?;
                if member.slot >= TASK_COUNT && record.child.id() != Some(member.id) {
                    return Err("BSP worker generation changed");
                }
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
            Ok(2 + queue.items().len())
        },
    )
}

#[cfg(feature = "dispatch-check")]
pub(super) static INSPECTIONS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

// The BSP alone writes the counters with IF masked. A nested idle
// wait may reset attempts::BASELINE, so retain our own entry sample.
#[cfg(feature = "lock-profile")]
pub(super) static PATHS: [core::sync::atomic::AtomicU64; 6] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 6];

// BSP-only profile totals. Yield, PIT without rollover, PIT with
// rollover. Each group records decisions then all attempts including idle.
#[cfg(feature = "lock-profile")]
pub(super) static SHARED: [core::sync::atomic::AtomicU64; 48] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 48];

#[cfg(feature = "lock-profile")]
// BSP writer only. Same slot, fixed slot or different dynamic slot,
// first on one ticket and then on multiple tickets, per SHARED phase.
pub(super) static DESTINATIONS: [core::sync::atomic::AtomicU64; 18] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 18];

#[cfg(feature = "lock-profile")]
pub(super) struct Dispatch {
    handed: Option<usize>,
    outcome: Option<usize>,
    start: u64,
    offset: usize,
}

#[cfg(feature = "lock-profile")]
impl Dispatch {
    pub(super) fn begin(timer: bool) -> Self {
        attempts::verify(BOOTSTRAP_CPU_SLOT);
        Self {
            handed: None,
            outcome: None,
            start: attempts::ATTEMPTS[BOOTSTRAP_CPU_SLOT].load(Ordering::Relaxed),
            offset: usize::from(timer) * 3,
        }
    }

    pub(super) fn selected(&mut self, current: usize, next: usize) {
        self.outcome =
            Some(2 * usize::from(current >= TASK_COUNT) + usize::from(next >= TASK_COUNT));
    }

    pub(super) fn no_selection(&mut self, current: usize, handed: bool, throttled: bool) {
        self.handed = handed.then_some(current);
        self.outcome = Some(if handed {
            4
        } else if throttled {
            5
        } else {
            6 + usize::from(current >= TASK_COUNT)
        });
    }

    pub(super) fn rolled(&mut self) {
        self.outcome = self.outcome.map(|i| i + 16);
    }
}

#[cfg(feature = "lock-profile")]
impl Drop for Dispatch {
    fn drop(&mut self) {
        let n = attempts::ATTEMPTS[BOOTSTRAP_CPU_SLOT].load(Ordering::Relaxed) - self.start;
        if n != 0 {
            let index =
                self.outcome.expect("unclassified shared dispatch") + 16 * (self.offset / 3);
            if let Some(previous) = self.handed {
                // The caller has drained Next and installed the final user
                // frame. Sample only its slot, never a task or space pointer.
                let next = BSP_TRAP.with(|entry| entry.expect("handoff without BSP trap").0);
                let target = if next == previous {
                    0
                } else if next < TASK_COUNT {
                    1
                } else {
                    2
                };
                let group = index / 16 * 6 + usize::from(n > 1) * 3;
                DESTINATIONS[group + target].fetch_add(1, Ordering::Relaxed);
            }
            SHARED[index].fetch_add(1, Ordering::Relaxed);
            SHARED[index + 8].fetch_add(n, Ordering::Relaxed);
        }
        PATHS[self.offset + usize::from(n != 0)].fetch_add(1, Ordering::Relaxed);
        PATHS[self.offset + 2].fetch_add(n, Ordering::Relaxed);
    }
}
