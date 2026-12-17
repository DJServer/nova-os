//! Share runnable user tasks between application processors.
//!
//! Each AP has its own FIFO run queue. The BSP queues a batch on the first
//! AP's queue. An AP takes the head of its own queue, or steals the head of
//! another CPU's queue when its own is empty. A slice preempted by the AP's
//! timer goes back to the tail of the AP's own queue, and if that queue then
//! holds more than the task, the AP wakes an idle CPU through the idle set
//! to steal. The AP asks each task to finish on its last slice, and an exit
//! call retires the task from the queues. See ADR 0081 and ADR 0109.
//!
//! The AP that ran a slice also settles the system call that ended it, while
//! it still owns the task. It serves yields and denials itself and hands
//! console writes to the BSP through a second queue. See ADR 0082.
//!
//! In an IPC batch, each client and echo task pair shares a channel. The AP
//! that runs a task serves its IPC calls under the channel's lock. A receive
//! that must wait parks the task off the queues, and the send or exit that
//! answers it queues the task on the serving AP's queue. See ADR 0110.

use core::{
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use nova_abi::{
    FrameAllocator,
    smp::{
        ApCall, Channel, ChannelCall, CpuMask, CpuQueues, IdleSet, RunQueue, SpinLock,
        USER_IPC_MODE, USER_QUEUE_MARKER, USER_QUEUE_MODE, ap_call,
    },
    user::{EXIT_VECTOR, IPC_VECTOR, STACK_TOP, TASK_OK},
};
use nova_hal::x86::{
    Register, UserContext,
    lapic::{self, TIMER_VECTOR, TLB_VECTOR, WAKE_VECTOR},
};

use super::{
    POLL_LIMIT, ReadyAp, apic_id,
    slices::{self, ApTask, Suspended},
};
use crate::{
    paging::{FrameWindow, TaskAddressSpace, TaskTemplate},
    tasks::BOOTSTRAP_CPU_SLOT,
};

/// Queue tasks use the AP task table after the dispatch probe's entry.
pub(super) const FIRST: usize = 1;
pub(super) const MAX_TASKS: usize = slices::TASKS - FIRST;
/// Each task is asked to finish on this slice, after three preemptions.
const SLICES: u32 = 4;
/// Polls without progress before the BSP gives up on a batch.
const COMPLETION_POLLS: usize = 2 * POLL_LIMIT;

/// Runnable AP task identifiers on per-CPU queues. Every CPU pushes, pops
/// and steals with interrupts masked.
pub(super) static QUEUES: CpuQueues<{ slices::TASKS }> = CpuQueues::new();
/// The CPU slot whose queue receives a batch and tasks the BSP served: the
/// first AP.
const INTAKE: usize = 1;
/// CPUs whose command loop may halt until a wake IPI.
pub(super) static IDLE: IdleSet = IdleSet::new();
/// Tasks whose pending system call only the BSP can serve. An AP pushes a
/// task after releasing it, and the BSP polls this queue while a batch runs.
static SERVICE: RunQueue<MAX_TASKS> = RunQueue::new();
// The APs count tasks that left the queue for good. A release increment
// follows each task's final release of execution.
static FINISHED: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);
// Slice outcomes of the current batch. The AP that owns a task counts its
// outcome before releasing it, so each count happens before the task's final
// FINISHED increment, which the BSP acquires.
static INTERRUPTED: AtomicUsize = AtomicUsize::new(0);
static YIELDS: AtomicUsize = AtomicUsize::new(0);
static DENIALS: AtomicUsize = AtomicUsize::new(0);
// Tasks an AP took from another CPU's queue. Each steal happens before the
// stolen task's final FINISHED increment.
static STEALS: AtomicUsize = AtomicUsize::new(0);
// The startup mode of the current batch. The BSP sets it while every AP is
// idle with empty queues, before it queues the batch.
static MODE: AtomicU64 = AtomicU64::new(0);
/// The channel of each IPC pair. Any CPU that runs one of the pair's tasks
/// takes its lock with interrupts masked.
static CHANNELS: [SpinLock<Channel>; MAX_TASKS / 2] =
    [const { SpinLock::new(Channel::new()) }; MAX_TASKS / 2];
// IPC outcomes of the current batch, counted before the counting task's
// final FINISHED increment like the other outcomes.
static MESSAGES: AtomicUsize = AtomicUsize::new(0);
static PARKS: AtomicUsize = AtomicUsize::new(0);
static WAKES: AtomicUsize = AtomicUsize::new(0);
static REMOTE_WAKES: AtomicUsize = AtomicUsize::new(0);
static CLOSED_SEEN: AtomicUsize = AtomicUsize::new(0);
/// The CPU slot on which each task last parked.
static PARKED_ON: [AtomicUsize; slices::TASKS] = [const { AtomicUsize::new(0) }; slices::TASKS];
// A batch that did not finish cleanly keeps its table entries and frames.
// Later batches then skip. Only the BSP accesses it.
static KEPT: AtomicBool = AtomicBool::new(false);

/// Tasks queued by one batch, with identifiers FIRST..FIRST + count.
pub(super) struct Batch {
    pub count: usize,
    recycled: usize,
}

/// Counted outcomes of a finished batch.
pub(super) struct Outcomes {
    /// Slices that ended in an interrupt rather than a call.
    pub interrupted: usize,
    pub yields: usize,
    pub denials: usize,
    /// Tasks taken from another CPU's queue.
    pub steals: usize,
    pub ipc: IpcOutcomes,
}

/// Counted IPC outcomes of a finished batch.
pub(super) struct IpcOutcomes {
    /// Words delivered by sends.
    pub messages: usize,
    /// Receives that parked their task.
    pub parks: usize,
    /// Parked tasks queued again, and those queued by another CPU than the
    /// one they parked on.
    pub wakes: usize,
    pub remote_wakes: usize,
    /// Receives answered with CLOSED after the peer exited.
    pub closed: usize,
}

impl Batch {
    pub fn ids(&self) -> core::ops::Range<usize> {
        FIRST..FIRST + self.count
    }
}

/// Publish and queue one more task than there are APs, each started in
/// `mode` with its identifier in RDI.
pub(super) fn launch(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    mode: u64,
    finish_on: u32,
) -> Result<Batch, &'static str> {
    if KEPT.load(Ordering::Relaxed) {
        return Err("earlier tasks are still reserved");
    }
    assert!(!QUEUES.has_work() && SERVICE.is_empty());
    let ipc = mode == USER_IPC_MODE;
    let mut count = (ap.count + 1).min(MAX_TASKS);
    if ipc {
        // IPC tasks come in client and echo pairs.
        count &= !1;
    }
    let mut spaces: [Option<TaskAddressSpace>; MAX_TASKS] = [const { None }; MAX_TASKS];
    for space in &mut spaces[..count] {
        match template.allocate(allocator, window) {
            Ok(allocated) => *space = Some(allocated),
            Err(_) => {
                for space in spaces.iter_mut().filter_map(Option::take) {
                    space.reclaim_frames(allocator, window);
                }
                return Err("no disposable tasks");
            }
        }
    }
    // Every AP is idle with an empty queue, so no AP updates these now.
    FINISHED.store(0, Ordering::Relaxed);
    FAILED.store(false, Ordering::Relaxed);
    INTERRUPTED.store(0, Ordering::Relaxed);
    YIELDS.store(0, Ordering::Relaxed);
    DENIALS.store(0, Ordering::Relaxed);
    STEALS.store(0, Ordering::Relaxed);
    MODE.store(mode, Ordering::Relaxed);
    for counter in [&MESSAGES, &PARKS, &WAKES, &REMOTE_WAKES, &CLOSED_SEEN] {
        counter.store(0, Ordering::Relaxed);
    }
    for channel in &CHANNELS {
        channel.with(|channel| *channel = Channel::new());
    }
    for (offset, space) in spaces.iter_mut().filter_map(Option::take).enumerate() {
        let id = FIRST + offset;
        let context = UserContext::initial(space.entry, STACK_TOP, id as u64, 0)
            .with_startup_argument(mode, 0);
        // SAFETY: The entry is unused: never published, or taken after an
        // earlier batch retired it. No task identifier is queued yet.
        unsafe { slices::publish(id, ApTask::new(space, context, finish_on)) };
    }
    let batch = Batch {
        count,
        recycled: allocator.recycled_frames(),
    };
    for id in batch.ids() {
        QUEUES.push(INTAKE, id);
    }
    Ok(batch)
}

/// Wake the APs and wait until every task of the batch left the queue for
/// good. Serve each forwarded system call with `serve`, which sets the task's
/// status as its execution owner, and then queue the task again.
pub(super) fn wait(
    batch: &Batch,
    mut serve: impl FnMut(usize) -> Result<(), &'static str>,
) -> Result<Outcomes, &'static str> {
    // SAFETY: A ReadyAp requires a working local APIC whose mode the BSP
    // confirmed, and the BSP is still in the bootstrap root with interrupts
    // masked.
    let lapic = unsafe { super::this_apic() };
    // SAFETY: The BSP owns its ICR and wakes only APs that announced idleness.
    unsafe {
        lapic.with_sender(|sender| {
            wake_idle(sender, batch.count);
            let mut finished = 0;
            let mut stalled = 0;
            while finished < batch.count {
                let mut progress = false;
                while let Some(id) = SERVICE.pop() {
                    serve(usize::from(id))?;
                    QUEUES.push(INTAKE, usize::from(id));
                    wake_idle(sender, 1);
                    progress = true;
                }
                let now = FINISHED.load(Ordering::Acquire);
                if now != finished {
                    finished = now;
                    progress = true;
                }
                if progress {
                    stalled = 0;
                } else if stalled == COMPLETION_POLLS {
                    return Err("tasks did not finish");
                } else {
                    stalled += 1;
                    core::hint::spin_loop();
                }
            }
            Ok(())
        })
    }?;
    if FAILED.load(Ordering::Acquire) {
        return Err("a task stopped unexpectedly");
    }
    Ok(Outcomes {
        interrupted: INTERRUPTED.load(Ordering::Relaxed),
        yields: YIELDS.load(Ordering::Relaxed),
        denials: DENIALS.load(Ordering::Relaxed),
        steals: STEALS.load(Ordering::Relaxed),
        ipc: IpcOutcomes {
            messages: MESSAGES.load(Ordering::Relaxed),
            parks: PARKS.load(Ordering::Relaxed),
            wakes: WAKES.load(Ordering::Relaxed),
            remote_wakes: REMOTE_WAKES.load(Ordering::Relaxed),
            closed: CLOSED_SEEN.load(Ordering::Relaxed),
        },
    })
}

/// Keep a batch that did not finish cleanly. An AP may still own one of its
/// tasks or use its root, so the entries and frames stay until shutdown.
pub(super) fn keep(batch: &Batch, allocator: &FrameAllocator<'_>) {
    KEPT.store(true, Ordering::Relaxed);
    assert_eq!(batch.recycled, allocator.recycled_frames());
}

/// Retire every task of a finished batch and return the frames reclaimed.
pub(super) fn reclaim(
    batch: Batch,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
) -> usize {
    let mut frames = 0;
    for id in batch.ids() {
        // SAFETY: Every task exited and released execution and its pins.
        assert!(unsafe { slices::space(id) }.retire());
        // SAFETY: Retirement excludes every later claim and pin.
        let task = unsafe { slices::take(id) }.space;
        frames += task
            .reclaim_frames(allocator, window)
            .iter()
            .flatten()
            .count();
    }
    assert_eq!(batch.recycled + frames, allocator.recycled_frames());
    frames
}

pub(crate) fn verify(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let batch = match launch(ap, template, allocator, window, USER_QUEUE_MODE, SLICES) {
        Ok(batch) => batch,
        Err(reason) => {
            writeln!(output, "Run queue: skipped ({reason}).").unwrap();
            return;
        }
    };
    let result =
        wait(&batch, |_| Err("a queued task made a forwarded call")).and_then(|outcomes| {
            if ap.count > 1 && outcomes.steals == 0 {
                return Err("no AP stole a task");
            }
            check(&batch, ap.count).map(|summary| (summary, outcomes.steals))
        });
    let ((cpus, migrations, slices), steals) = match result {
        Ok(summary) => summary,
        Err(reason) => {
            keep(&batch, allocator);
            writeln!(output, "Run queue: kept the tasks reserved ({reason}).").unwrap();
            return;
        }
    };
    let count = batch.count;
    let frames = reclaim(batch, allocator, window);
    writeln!(
        output,
        "Run queue: {count} tasks finished {slices} slices on {} APs with {steals} steals and {migrations} migrations; {frames} frames reclaimed.",
        cpus.count()
    )
    .unwrap();
}

/// Check every finished task and return the CPUs used, the migrations and
/// the slices run. A task finishes on its last slice unless an interrupt
/// ends that slice first.
fn check(batch: &Batch, aps: usize) -> Result<(CpuMask, u32, u32), &'static str> {
    let mut used = CpuMask::EMPTY;
    let mut migrations = 0;
    let mut slices = 0;
    for id in batch.ids() {
        // SAFETY: `launch` published every entry it queued.
        let (cpus, ran) = unsafe {
            slices::edit(id, |task| {
                let expected = USER_QUEUE_MARKER ^ id as u64;
                (task.stop.vector == EXIT_VECTOR
                    && task.slices >= SLICES
                    && task.context.register(Register::Rax) == expected
                    && task.context.register(Register::High(10)) != 0)
                    .then_some((task.cpus, task.slices))
                    .ok_or("a task finished with the wrong state")
            })
        }?;
        used |= ap_cpus(cpus)?;
        slices += ran;
        migrations += cpus.count() as u32 - 1;
    }
    if aps == 1 && (used.count() != 1 || migrations != 0) {
        return Err("invalid single AP placement");
    }
    if aps > 1 && used.count() < 2 {
        return Err("the tasks did not spread over APs");
    }
    Ok((used, migrations, slices))
}

/// The CPUs that ran a queued task, which must not include the BSP.
pub(super) fn ap_cpus(cpus: CpuMask) -> Result<CpuMask, &'static str> {
    if cpus.contains(BOOTSTRAP_CPU_SLOT) {
        Err("the BSP ran a queued task")
    } else {
        Ok(cpus)
    }
}

/// Wake one announced CPU for each of `tasks` tasks just queued, or fewer
/// if fewer CPUs are idle. Each woken CPU checks the queue again.
pub(super) fn wake_idle(sender: &lapic::Sender<'_>, tasks: usize) {
    for _ in 0..tasks {
        let Some(cpu) = IDLE.take_any() else {
            return;
        };
        if !sender.wake(apic_id(cpu)) {
            // Leave the CPU announced so that a later producer retries it.
            IDLE.announce(cpu);
            return;
        }
    }
}

/// Take the next task for AP `cpu`: the head of its own queue, or one
/// stolen from another CPU's queue.
pub(super) fn next(cpu: usize) -> Option<usize> {
    let (id, from) = QUEUES.take(cpu)?;
    if from != cpu {
        STEALS.fetch_add(1, Ordering::Relaxed);
    }
    Some(id)
}

/// Whether any CPU's queue holds a task this AP could take.
pub(super) fn has_work() -> bool {
    QUEUES.has_work()
}

/// What happens to a task after its slice. `wake` asks the AP to queue the
/// task's IPC peer, which the call made ready.
enum Next {
    Run { wake: bool },
    Park,
    Forward,
    Exit { wake: bool },
    Fail,
}

/// An IPC task's channel and role: odd identifiers are clients, role 0.
fn channel(id: usize) -> (&'static SpinLock<Channel>, usize) {
    let index = id - FIRST;
    (&CHANNELS[index / 2], index % 2)
}

fn peer(id: usize) -> usize {
    FIRST + ((id - FIRST) ^ 1)
}

fn ipc_batch() -> bool {
    MODE.load(Ordering::Relaxed) == USER_IPC_MODE
}

/// Before a slice, deliver the reply that woke a parked IPC task.
pub(super) fn prepare(id: usize, context: &mut UserContext) {
    if !ipc_batch() {
        return;
    }
    let (channel, role) = channel(id);
    if let Some(reply) = channel.with(|channel| channel.resume(role)) {
        if reply.status == nova_abi::ipc::CLOSED {
            CLOSED_SEEN.fetch_add(1, Ordering::Relaxed);
        }
        context.set_ipc_reply(reply);
    }
}

/// Serve an IPC task's call on its channel while this AP owns the task.
fn decide_ipc(task: &mut Suspended<'_>, id: usize) -> Option<Next> {
    let (channel, role) = channel(id);
    if task.stop.vector == EXIT_VECTOR {
        return Some(Next::Exit {
            wake: channel.with(|channel| channel.close(role)),
        });
    }
    if task.stop.vector != IPC_VECTOR {
        return None;
    }
    let operation = task.context.operation();
    let (handle, value) = task.context.arguments();
    Some(
        match channel.with(|channel| channel.call(role, operation, handle, value)) {
            ChannelCall::Done { reply, wake } => {
                if operation == nova_abi::ipc::SEND && reply.status == nova_abi::ipc::OK {
                    MESSAGES.fetch_add(1, Ordering::Relaxed);
                }
                if reply.status == nova_abi::ipc::CLOSED {
                    CLOSED_SEEN.fetch_add(1, Ordering::Relaxed);
                }
                task.context.set_ipc_reply(reply);
                Next::Run { wake }
            }
            ChannelCall::Park => {
                PARKS.fetch_add(1, Ordering::Relaxed);
                Next::Park
            }
        },
    )
}

/// Decide a slice's outcome as the task's execution owner. A call the AP
/// serves itself gets its status here.
fn decide(mut task: Suspended<'_>, id: usize) -> Next {
    // The timer preempts a slice. A producer may also take this CPU from the
    // idle set just before the CPU finds the work itself, so its wake IPI can
    // arrive during a slice. The trap entry already acknowledged either.
    if [WAKE_VECTOR, TIMER_VECTOR, TLB_VECTOR]
        .iter()
        .any(|&vector| task.stop.vector == u64::from(vector))
    {
        INTERRUPTED.fetch_add(1, Ordering::Relaxed);
        return Next::Run { wake: false };
    }
    if ipc_batch()
        && let Some(next) = decide_ipc(&mut task, id)
    {
        return next;
    }
    match ap_call(task.stop.vector, task.context.operation()) {
        Some(ApCall::Yield) => {
            task.context.set_status(TASK_OK);
            YIELDS.fetch_add(1, Ordering::Relaxed);
            Next::Run { wake: false }
        }
        Some(ApCall::Deny(status)) => {
            task.context.set_status(status);
            DENIALS.fetch_add(1, Ordering::Relaxed);
            Next::Run { wake: false }
        }
        Some(ApCall::Forward) => Next::Forward,
        Some(ApCall::Exit) => Next::Exit { wake: false },
        None => Next::Fail,
    }
}

/// Settle a queued task's slice on the AP that ran it, then release the task
/// and queue it where its outcome belongs.
///
/// # Safety
/// Call on that AP in ring zero with interrupts masked, on the bootstrap root
/// after `slices::suspend`, with its local APIC mapped.
pub(super) unsafe fn settle(id: usize, cpu: usize) {
    // SAFETY: The caller's contract is `depart`'s.
    match unsafe { slices::depart(id, cpu, |task| decide(task, id)) } {
        Some(Next::Run { wake }) => {
            QUEUES.push(cpu, id);
            if wake {
                queue_woken(peer(id), cpu);
            }
            share_surplus(cpu);
        }
        Some(Next::Park) => {
            PARKED_ON[id].store(cpu, Ordering::Relaxed);
            let (channel, role) = channel(id);
            // A reply that arrived while this AP still owned the task left
            // it ready, and this AP queues it.
            if channel.with(|channel| channel.parked(role)) {
                queue_woken(id, cpu);
                share_surplus(cpu);
            }
        }
        Some(Next::Forward) => assert!(SERVICE.push(id as u8)),
        Some(Next::Exit { wake }) => {
            if wake {
                queue_woken(peer(id), cpu);
                share_surplus(cpu);
            }
            finish(false);
        }
        Some(Next::Fail) | None => finish(true),
    }
}

/// Queue a parked task that a call on AP `cpu` made ready.
fn queue_woken(id: usize, cpu: usize) {
    WAKES.fetch_add(1, Ordering::Relaxed);
    if PARKED_ON[id].load(Ordering::Relaxed) != cpu {
        REMOTE_WAKES.fetch_add(1, Ordering::Relaxed);
    }
    QUEUES.push(cpu, id);
}

/// Wake an idle CPU to steal if AP `cpu`'s queue holds more than one task.
fn share_surplus(cpu: usize) {
    if QUEUES.len(cpu) > 1 {
        // SAFETY: Each CPU owns its own ICR. This ready AP confirmed its
        // local APIC mode and runs on the bootstrap root.
        unsafe { super::this_apic().with_sender(|sender| wake_idle(sender, 1)) };
    }
}

/// Record a queued task that this AP refused to start and never claimed.
pub(super) fn refused() {
    finish(true);
}

fn finish(failed: bool) {
    if failed {
        FAILED.store(true, Ordering::Release);
    }
    FINISHED.fetch_add(1, Ordering::Release);
}
