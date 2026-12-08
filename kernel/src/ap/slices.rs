//! Tasks that application processors run one user slice at a time.
//!
//! Each entry holds a task's address space and its suspended context. The
//! task's execution owner alone reads or writes the context and its slice
//! record: claiming execution acquires them and releasing it publishes them.
//! A slice ends at the task's next entry to ring zero. See ADR 0080.

use core::{mem::MaybeUninit, sync::atomic::Ordering};
use nova_abi::smp::{AtomicCpuMask, CpuMask};
use nova_hal::x86::{self, Register, UserContext, lapic};

use crate::{paging::TaskAddressSpace, tasks::BOOTSTRAP_CPU_SLOT};

/// One task for the dispatch probe and up to eight for the run queue.
pub(super) const TASKS: usize = 9;
pub(super) const REJECTED: u64 = u64::MAX;

#[derive(Clone, Copy)]
pub(super) struct Stop {
    pub vector: u64,
    pub error: u64,
    pub fault_address: u64,
}

impl Stop {
    pub const NONE: Self = Self {
        vector: 0,
        error: 0,
        fault_address: 0,
    };
}

pub(super) struct ApTask {
    pub space: TaskAddressSpace,
    pub context: UserContext,
    pub stop: Stop,
    /// Slices started so far.
    pub slices: u32,
    /// Before this slice starts, set R11 to ask the task to finish. Zero
    /// never asks.
    pub finish_on: u32,
    /// Every CPU slot that started a slice of this task.
    pub cpus: AtomicCpuMask,
}

impl ApTask {
    pub fn new(space: TaskAddressSpace, context: UserContext, finish_on: u32) -> Self {
        Self {
            space,
            context,
            stop: Stop::NONE,
            slices: 0,
            finish_on,
            cpus: AtomicCpuMask::new(),
        }
    }
}

// The BSP publishes each entry before any AP can be asked to run it. A failed
// exchange keeps the entry and its frames here until shutdown, even if an AP
// still owns the task or uses its root.
static mut TABLE: [MaybeUninit<ApTask>; TASKS] = [const { MaybeUninit::uninit() }; TASKS];

fn entry(id: usize) -> *mut ApTask {
    assert!(id < TASKS);
    // SAFETY: The index is in bounds of the static table.
    unsafe { (&raw mut TABLE).cast::<ApTask>().add(id) }
}

/// # Safety
/// The entry is unused: never published, or taken after retirement.
pub(super) unsafe fn publish(id: usize, task: ApTask) {
    // SAFETY: No CPU can reach an unused entry.
    unsafe { entry(id).write(task) };
}

/// # Safety
/// The entry is published. Only the space's atomics are shared.
pub(super) unsafe fn space(id: usize) -> &'static TaskAddressSpace {
    // SAFETY: The caller confirmed publication; the space stays in place.
    unsafe { &(*entry(id)).space }
}

/// # Safety
/// The entry is published and its space retired, so no CPU can claim or pin it.
pub(super) unsafe fn take(id: usize) -> ApTask {
    // SAFETY: Retirement excludes every other access to the entry.
    unsafe { entry(id).read() }
}

/// What the execution owner sees of a suspended task.
pub(super) struct Suspended<'a> {
    pub context: &'a mut UserContext,
    pub stop: Stop,
    pub slices: u32,
    pub cpus: CpuMask,
}

/// Inspect or change a suspended task as its execution owner on the BSP.
///
/// # Safety
/// The entry is published.
pub(super) unsafe fn edit<T>(
    id: usize,
    operation: impl FnOnce(Suspended<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let task = entry(id);
    // SAFETY: The caller confirmed publication.
    let space = unsafe { space(id) };
    if !space.resident_cpus().is_empty() || !space.claim_execution(BOOTSTRAP_CPU_SLOT) {
        return Err("an AP did not give up the task");
    }
    // SAFETY: The claim made the BSP the sole owner of these fields. The
    // space and its atomics are not part of the exclusive borrow.
    let result = operation(unsafe {
        Suspended {
            context: &mut (*task).context,
            stop: (*task).stop,
            slices: (*task).slices,
            cpus: (*task).cpus.load(Ordering::Relaxed),
        }
    });
    assert!(space.release_execution(BOOTSTRAP_CPU_SLOT));
    result
}

/// Start a slice of task `id` on this AP, or refuse it. Once this AP owns
/// the task, `prepare` may change its context, for example to deliver the
/// reply that woke it.
///
/// # Safety
/// The entry is published and stays so until the task is retired. Call on
/// the AP `cpu` in ring zero on the bootstrap root with interrupts masked,
/// after recording `id` for the ring-three entry.
pub(super) unsafe fn start(
    id: usize,
    cpu: usize,
    kernel_root: u64,
    lapic: &lapic::LocalApic,
    preempt: Option<u32>,
    prepare: impl FnOnce(usize, &mut UserContext),
) -> u64 {
    let task = entry(id);
    // SAFETY: The caller confirmed publication.
    let space = unsafe { space(id) };
    // SAFETY: PCID is disabled and the AP is executing in ring zero.
    if unsafe { x86::active_root() } != kernel_root || !space.claim_execution(cpu) {
        return REJECTED;
    }
    if !space.pin_on(cpu) {
        assert!(space.release_execution(cpu));
        return REJECTED;
    }
    // SAFETY: The claim made this AP the owner of the context and record.
    let context = unsafe {
        (*task).slices += 1;
        (*task).cpus.insert(cpu, Ordering::Relaxed);
        if (*task).slices == (*task).finish_on {
            (*task).context.set_register(Register::High(11), 1);
        }
        prepare(id, &mut (*task).context);
        (*task).context
    };
    match preempt {
        Some(ticks) => lapic.arm_one_shot(ticks),
        None => lapic.stop_timer(),
    }
    // SAFETY: The pinned root keeps every AP supervisor mapping. This AP's
    // GDT holds the user segments and every AP gate switches to this AP's
    // IST. The ring-three gates save the context and never return here.
    unsafe {
        x86::switch_root(space.root());
        x86::enable_user_floating_point();
        x86::resume_user(&context)
    }
}

/// Save the context of the slice that just entered ring zero.
///
/// # Safety
/// Call on the AP `cpu` from its ring-three entry for the task it started,
/// with that task's root still active and interrupts masked.
pub(super) unsafe fn suspend(id: usize, cpu: usize, context: UserContext, stop: Stop) -> bool {
    if id >= TASKS {
        return false;
    }
    let task = entry(id);
    // SAFETY: A started task is published. Its atomics confirm the owner.
    let space = unsafe { space(id) };
    if space.execution_cpu() != Some(cpu) || !context.is_user() {
        return false;
    }
    // SAFETY: This AP owns the context until it releases execution.
    unsafe {
        (*task).context = context;
        (*task).stop = stop;
    }
    true
}

/// End the slice after this AP left the task root. While the AP still owns
/// the task, `settle` may inspect the stop and change the context, for
/// example to return a system call's status. Return what `settle` decided,
/// or `None` if the AP did not hold the task as expected. Act on the result
/// only after this returns: the task is released by then, so another CPU can
/// claim it.
///
/// # Safety
/// The AP switched back to the bootstrap root after `suspend`, which flushed
/// its translations of the task.
pub(super) unsafe fn depart<T>(
    id: usize,
    cpu: usize,
    settle: impl FnOnce(Suspended<'_>) -> T,
) -> Option<T> {
    let task = entry(id);
    // SAFETY: The task is published.
    let space = unsafe { space(id) };
    // SAFETY: The caller switched roots and flushed the task's translations.
    if !unsafe { space.unpin_after_switch(cpu) } || space.execution_cpu() != Some(cpu) {
        return None;
    }
    // SAFETY: This AP still owns execution, and with it the context and the
    // slice record. The space and its atomics are not part of the borrow.
    let decision = settle(unsafe {
        Suspended {
            context: &mut (*task).context,
            stop: (*task).stop,
            slices: (*task).slices,
            cpus: (*task).cpus.load(Ordering::Relaxed),
        }
    });
    space.release_execution(cpu).then_some(decision)
}
