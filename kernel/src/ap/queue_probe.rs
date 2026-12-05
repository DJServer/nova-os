//! Share runnable user tasks between application processors.
//!
//! Idle APs take tasks from one FIFO. A slice preempted by the AP's timer goes
//! back to the tail, and the AP wakes an idle CPU through the idle set before
//! taking the head itself. With one more task than APs, tasks move between
//! APs. The AP asks each task to finish on its last slice, and an exit call
//! retires the task from the queue. See ADR 0081.

use core::{
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use nova_abi::{
    FrameAllocator,
    smp::{IdleSet, RunQueue, USER_QUEUE_MARKER, USER_QUEUE_MODE},
    user::{EXIT_VECTOR, STACK_TOP},
};
use nova_hal::x86::{
    Register, UserContext,
    lapic::{self, TIMER_VECTOR},
};

use super::{
    POLL_LIMIT, ReadyAp, apic_id,
    slices::{self, ApTask, REJECTED},
};
use crate::paging::{FrameWindow, LOCAL_APIC_ADDRESS, TaskAddressSpace, TaskTemplate};

/// Queue tasks use the AP task table after the dispatch probe's entry.
const FIRST: usize = 1;
const MAX_TASKS: usize = slices::TASKS - FIRST;
/// Each task is asked to finish on this slice, after three preemptions.
const SLICES: u32 = 4;
const COMPLETION_POLLS: usize = 2 * POLL_LIMIT;

/// Runnable AP task identifiers. Every CPU pushes and pops with interrupts masked.
pub(super) static QUEUE: RunQueue<MAX_TASKS> = RunQueue::new();
/// CPUs whose command loop may halt until a wake IPI.
pub(super) static IDLE: IdleSet = IdleSet::new();
// The APs count tasks that left the queue for good. A release increment
// follows each task's final release of execution.
static FINISHED: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);

pub(crate) fn verify(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let count = (ap.count + 1).min(MAX_TASKS);
    let mut spaces: [Option<TaskAddressSpace>; MAX_TASKS] = [const { None }; MAX_TASKS];
    for space in &mut spaces[..count] {
        match template.allocate(allocator, window) {
            Ok(allocated) => *space = Some(allocated),
            Err(_) => {
                for space in spaces.iter_mut().filter_map(Option::take) {
                    space.reclaim_frames(allocator, window);
                }
                writeln!(output, "Run queue: skipped (no disposable tasks).").unwrap();
                return;
            }
        }
    }
    for (offset, space) in spaces.iter_mut().filter_map(Option::take).enumerate() {
        let id = FIRST + offset;
        let context = UserContext::initial(space.entry, STACK_TOP, id as u64, 0)
            .with_startup_argument(USER_QUEUE_MODE, 0);
        // SAFETY: The entry is unused and no task identifier is queued yet.
        unsafe { slices::publish(id, ApTask::new(space, context, SLICES)) };
    }
    let recycled = allocator.recycled_frames();
    for id in FIRST..FIRST + count {
        assert!(QUEUE.push(id as u8));
    }
    // SAFETY: A ReadyAp requires a working, mapped xAPIC and the BSP is still
    // in the bootstrap root with interrupts masked.
    let lapic = unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) };
    // SAFETY: The BSP owns its ICR and wakes only APs that announced idleness.
    unsafe { lapic.with_sender(wake_idle) };
    let finished = (0..COMPLETION_POLLS).any(|_| {
        core::hint::spin_loop();
        FINISHED.load(Ordering::Acquire) == count
    });
    let result = if !finished {
        Err("tasks did not finish")
    } else if FAILED.load(Ordering::Acquire) {
        Err("a task stopped unexpectedly")
    } else {
        check(count)
    };
    let (cpus, migrations) = match result {
        Ok(summary) => summary,
        Err(reason) => {
            assert_eq!(recycled, allocator.recycled_frames());
            writeln!(output, "Run queue: kept the tasks reserved ({reason}).").unwrap();
            return;
        }
    };
    let mut frames = 0;
    for id in FIRST..FIRST + count {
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
    assert_eq!(recycled + frames, allocator.recycled_frames());
    writeln!(
        output,
        "Run queue: {count} tasks finished {} slices on {} APs with {migrations} migrations; {frames} frames reclaimed.",
        count as u32 * SLICES,
        cpus.count_ones()
    )
    .unwrap();
}

/// Check every finished task and return the CPUs used and the migrations.
fn check(count: usize) -> Result<(u64, u32), &'static str> {
    let mut used = 0;
    let mut migrations = 0;
    for id in FIRST..FIRST + count {
        // SAFETY: `verify` published every entry it queued.
        let cpus = unsafe {
            slices::edit(id, |task| {
                let expected = USER_QUEUE_MARKER ^ id as u64;
                (task.stop.vector == EXIT_VECTOR
                    && task.slices == SLICES
                    && task.context.register(Register::Rax) == expected
                    && task.context.register(Register::High(10)) != 0)
                    .then_some(task.cpus)
                    .ok_or("a task finished with the wrong state")
            })
        }?;
        if cpus & 1 != 0 {
            return Err("the BSP ran a queued task");
        }
        used |= cpus;
        migrations += cpus.count_ones() - 1;
    }
    if used.count_ones() < 2 || migrations == 0 {
        return Err("the tasks did not move between APs");
    }
    Ok((used, migrations))
}

fn wake_idle(sender: &lapic::Sender<'_>) {
    while let Some(cpu) = IDLE.take_any() {
        if !sender.wake(apic_id(cpu)) {
            // Leave the CPU announced so that a later producer retries it.
            IDLE.announce(cpu);
            return;
        }
    }
}

/// Take the next queued task, if any.
pub(super) fn next() -> Option<usize> {
    QUEUE.pop().map(usize::from)
}

/// Settle a queued task's slice on the AP that ran it.
///
/// # Safety
/// Call on that AP in ring zero with interrupts masked, after it released
/// the task, with its local APIC mapped.
pub(super) unsafe fn after_slice(id: usize, answer: u64) {
    if answer == u64::from(TIMER_VECTOR) {
        assert!(QUEUE.push(id as u8));
        // SAFETY: Each CPU owns its own ICR and this AP's xAPIC is mapped.
        unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS).with_sender(wake_idle) };
        return;
    }
    if answer != EXIT_VECTOR || answer == REJECTED {
        FAILED.store(true, Ordering::Release);
    }
    FINISHED.fetch_add(1, Ordering::Release);
}
