//! Run a disposable ring-three task on application processors.
//!
//! The BSP publishes one task built from the first user program, started in
//! its AP probe mode. It hands the task to an AP for one slice at a time.
//! Each slice ends at the task's first entry to ring zero: a system call, a
//! local interrupt or an exception. The AP saves the context with the task
//! and gives up execution, so the next slice can run on any CPU.

use core::{fmt::Write, mem::MaybeUninit};
use nova_abi::{
    FrameAllocator,
    smp::{
        USER_PROBE_DONE, USER_PROBE_FAULT_ADDRESS, USER_PROBE_MARKER, USER_PROBE_MODE,
        USER_PROBE_REPLY, user_protection_read,
    },
    user::{EXIT_VECTOR, STACK_TOP, TASK_CONTROL_VECTOR},
};
use nova_hal::x86::{
    self, Register, UserContext,
    lapic::{self, TIMER_VECTOR},
};

use super::{PAGE_FAULT, ReadyAp, residency_probe::request};
use crate::{
    paging::{FrameWindow, LOCAL_APIC_ADDRESS, TaskAddressSpace, TaskTemplate},
    tasks::BOOTSTRAP_CPU_SLOT,
};

pub(super) const RUN: u64 = 3;
pub(super) const RUN_TIMED: u64 = 4;
pub(super) const PING: u64 = 5;
const REJECTED: u64 = u64::MAX;
// Long enough for the task to reach its loop under TCG, short enough to
// preempt it well inside the BSP's polling budget.
const PREEMPT_TICKS: u32 = 1_000_000;

#[derive(Clone, Copy)]
pub(super) struct Stop {
    pub vector: u64,
    pub error: u64,
    pub fault_address: u64,
}

struct Probe {
    space: TaskAddressSpace,
    // The execution owner alone reads or writes the context and stop record.
    // Claiming execution acquires them; releasing it publishes them.
    context: UserContext,
    stop: Stop,
}

// The BSP publishes the probe once. A failed exchange keeps it and its frames
// here until shutdown, even if an AP still owns the task or uses its root.
static mut PROBE: MaybeUninit<Probe> = MaybeUninit::uninit();

fn probe() -> *mut Probe {
    (&raw mut PROBE).cast()
}

pub(crate) fn verify(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let Ok(space) = template.allocate(allocator, window) else {
        writeln!(output, "AP user dispatch: skipped (no disposable task).").unwrap();
        return;
    };
    let context = UserContext::initial(space.entry, STACK_TOP, 0, 0)
        .with_startup_argument(USER_PROBE_MODE, 0);
    let stop = Stop {
        vector: 0,
        error: 0,
        fault_address: 0,
    };
    // SAFETY: The ReadyAp token is used for one publication before any AP
    // can receive a RUN command.
    unsafe {
        probe().write(Probe {
            space,
            context,
            stop,
        })
    };
    let recycled = allocator.recycled_frames();
    // SAFETY: A ReadyAp requires a working, mapped xAPIC and the BSP is still
    // in the bootstrap root with interrupts masked.
    let lapic = unsafe { lapic::LocalApic::new(LOCAL_APIC_ADDRESS) };
    let first = (ap.index, ap.id);
    let second = ap.peer.unwrap_or(first);
    // SAFETY: The BSP owns its ICR and sends only to the APs in the token.
    let result = unsafe { lapic.with_sender(|sender| exercise(first, second, sender)) };
    if let Err(reason) = result {
        assert_eq!(recycled, allocator.recycled_frames());
        writeln!(
            output,
            "AP user dispatch: kept the task reserved ({reason})."
        )
        .unwrap();
        return;
    }
    // SAFETY: The probe is initialized and no AP owns or holds it.
    let space = unsafe { &(*probe()).space };
    if !space.retire() {
        writeln!(
            output,
            "AP user dispatch: kept the task reserved (still owned or resident)."
        )
        .unwrap();
        return;
    }
    // SAFETY: Retirement excludes every later claim and pin, and no pending
    // command refers to the probe.
    let task = unsafe { probe().read() }.space;
    let frames = task
        .reclaim_frames(allocator, window)
        .iter()
        .flatten()
        .count();
    assert_eq!(recycled + frames, allocator.recycled_frames());
    writeln!(
        output,
        "AP user dispatch: AP {} returned a system call, AP {} preempted the task by timer, AP {} resumed it to exit.",
        first.1, second.1, first.1
    )
    .unwrap();
    writeln!(
        output,
        "AP user dispatch: user #PF at 0x{USER_PROBE_FAULT_ADDRESS:x} isolated on AP {}; {frames} frames reclaimed.",
        first.1
    )
    .unwrap();
}

fn exercise(
    first: (usize, u32),
    second: (usize, u32),
    sender: &lapic::Sender<'_>,
) -> Result<(), &'static str> {
    let mut entered = 0;
    // The task starts with a clean FP image, loads its markers and calls the kernel.
    slice(first, sender, RUN, TASK_CONTROL_VECTOR)?;
    edit(|context, _| {
        if context.register(Register::Rax) != USER_PROBE_MARKER || !markers(context) {
            return Err("the system call did not save the task's registers");
        }
        entered = context.instruction_pointer();
        context.set_status(USER_PROBE_REPLY);
        Ok(())
    })?;
    // It checks the reply, clobbers GS and spins until the AP timer fires.
    slice(second, sender, RUN_TIMED, u64::from(TIMER_VECTOR))?;
    edit(|context, _| {
        if context.register(Register::High(10)) == 0
            || context.instruction_pointer() == entered
            || !markers(context)
        {
            return Err("the timer did not preempt the task in its loop");
        }
        context.set_register(Register::High(11), 1);
        Ok(())
    })?;
    // It leaves the loop on the other AP, verifies its state and exits.
    slice(first, sender, RUN, EXIT_VECTOR)?;
    edit(|context, _| {
        (context.register(Register::Rax) == USER_PROBE_DONE && markers(context))
            .then_some(())
            .ok_or("the resumed task did not keep its state")
    })?;
    // Resumed after its exit call, it reads a supervisor page.
    slice(first, sender, RUN, PAGE_FAULT)?;
    edit(|_, stop| {
        (user_protection_read(stop.error) && stop.fault_address == USER_PROBE_FAULT_ADDRESS)
            .then_some(())
            .ok_or("the user fault was not reported")
    })?;
    for ap in [first, second] {
        if request(ap, sender, PING)? != ap.0 as u64 + 1 {
            return Err("an AP stopped serving commands after the task");
        }
    }
    Ok(())
}

fn markers(context: &UserContext) -> bool {
    let expected = [
        (Register::Rbx, 0),
        (Register::Rbp, 1),
        (Register::High(12), 2),
        (Register::High(13), 3),
        (Register::High(14), 4),
        (Register::High(15), 5),
    ];
    expected
        .iter()
        .all(|&(register, offset)| context.register(register) == USER_PROBE_MARKER + offset)
        && context.xmm_low(0) == USER_PROBE_MARKER
        && context.xmm_low(15) == USER_PROBE_MARKER + 5
}

fn slice(
    ap: (usize, u32),
    sender: &lapic::Sender<'_>,
    operation: u64,
    expected: u64,
) -> Result<(), &'static str> {
    match request(ap, sender, operation)? {
        answer if answer == expected => Ok(()),
        REJECTED => Err("an AP refused the task"),
        _ => Err("the task stopped at an unexpected vector"),
    }
}

/// Inspect or change the suspended task as its execution owner.
fn edit<T>(
    operation: impl FnOnce(&mut UserContext, Stop) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let probe = probe();
    // SAFETY: The probe is initialized. Only the space's atomics are shared.
    let space = unsafe { &(*probe).space };
    if space.resident_cpus() != 0 || !space.claim_execution(BOOTSTRAP_CPU_SLOT) {
        return Err("the AP did not give up the task");
    }
    // SAFETY: The claim made the BSP the sole owner of the context.
    let result = unsafe { operation(&mut (*probe).context, (*probe).stop) };
    assert!(space.release_execution(BOOTSTRAP_CPU_SLOT));
    result
}

/// Start a requested slice, or answer a ping.
///
/// # Safety
/// The BSP published the probe and keeps it until it retires the task. Call
/// on the AP `cpu` in ring zero on the bootstrap root with interrupts masked,
/// after recording the request generation for the ring-three entry.
pub(super) unsafe fn command(
    operation: u64,
    cpu: usize,
    kernel_root: u64,
    lapic: &lapic::LocalApic,
) -> u64 {
    if operation == PING {
        return cpu as u64;
    }
    let probe = probe();
    // SAFETY: The probe is initialized. Only the space's atomics are shared.
    let space = unsafe { &(*probe).space };
    // SAFETY: PCID is disabled and the AP is executing in ring zero.
    if unsafe { x86::active_root() } != kernel_root || !space.claim_execution(cpu) {
        return REJECTED;
    }
    if !space.pin_on(cpu) {
        assert!(space.release_execution(cpu));
        return REJECTED;
    }
    // SAFETY: The claim made this AP the context's sole owner.
    let context = unsafe { (*probe).context };
    if operation == RUN_TIMED {
        lapic.arm_one_shot(PREEMPT_TICKS);
    } else {
        lapic.stop_timer();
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
/// Call on the AP `cpu` from its ring-three entry, with the task root still
/// active and interrupts masked.
pub(super) unsafe fn suspend(cpu: usize, context: UserContext, stop: Stop) -> bool {
    let probe = probe();
    // SAFETY: Only a probe slice runs user code on an AP, so the probe is
    // initialized. Its atomics confirm this AP still owns the task.
    let space = unsafe { &(*probe).space };
    if space.execution_cpu() != Some(cpu) || !context.is_user() {
        return false;
    }
    // SAFETY: This AP owns the context until it releases execution.
    unsafe {
        (*probe).context = context;
        (*probe).stop = stop;
    }
    true
}

/// End the slice after this AP left the task root, and report its stop.
///
/// # Safety
/// The AP switched back to the bootstrap root after `suspend`, which flushed
/// its translations of the task.
pub(super) unsafe fn depart(cpu: usize) -> u64 {
    let probe = probe();
    // SAFETY: The probe is initialized and this AP owns its stop record.
    let (space, vector) = unsafe { (&(*probe).space, (*probe).stop.vector) };
    // SAFETY: The caller switched roots and flushed the task's translations.
    if unsafe { space.unpin_after_switch(cpu) } && space.release_execution(cpu) {
        vector
    } else {
        REJECTED
    }
}
