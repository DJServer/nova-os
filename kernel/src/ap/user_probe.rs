//! Run a disposable ring-three task on application processors.
//!
//! The BSP publishes one task built from the first user program, started in
//! its AP probe mode. It hands the task to an AP for one slice at a time.
//! Each slice ends at the task's first entry to ring zero: a system call, a
//! local interrupt or an exception. The AP saves the context with the task
//! and gives up execution, so the next slice can run on any CPU.

use core::fmt::Write;
use nova_abi::{
    FrameAllocator,
    smp::{
        USER_PROBE_DONE, USER_PROBE_FAULT_ADDRESS, USER_PROBE_MARKER, USER_PROBE_MODE,
        USER_PROBE_REPLY, user_protection_read,
    },
    user::{EXIT_VECTOR, STACK_TOP, TASK_CONTROL_VECTOR},
};
use nova_hal::x86::{
    Register, UserContext,
    lapic::{self, TIMER_VECTOR},
};

use super::{
    PAGE_FAULT, ReadyAp,
    residency_probe::request,
    slices::{self, ApTask, REJECTED, Suspended},
};
use crate::paging::{FrameWindow, TaskTemplate};

pub(super) const RUN: u64 = 3;
pub(super) const RUN_TIMED: u64 = 4;
pub(super) const PING: u64 = 5;
/// The probe's entry in the AP task table.
pub(super) const TASK: usize = 0;
// Long enough for the task to reach its loop under TCG, short enough to
// preempt it well inside the BSP's polling budget.
pub(super) const PREEMPT_TICKS: u32 = 1_000_000;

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
    // SAFETY: The entry is unused and no AP can be asked to run it yet.
    unsafe { slices::publish(TASK, ApTask::new(space, context, 0)) };
    let recycled = allocator.recycled_frames();
    // SAFETY: A ReadyAp requires a working local APIC whose mode the BSP
    // confirmed, and the BSP is still in the bootstrap root with interrupts
    // masked.
    let lapic = unsafe { super::this_apic() };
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
    // SAFETY: The entry is published and no AP owns or holds the task.
    if !unsafe { slices::space(TASK) }.retire() {
        writeln!(
            output,
            "AP user dispatch: kept the task reserved (still owned or resident)."
        )
        .unwrap();
        return;
    }
    // SAFETY: Retirement excludes every later claim and pin, and no pending
    // command refers to the task.
    let task = unsafe { slices::take(TASK) }.space;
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
    edit(|Suspended { context, .. }| {
        if context.register(Register::Rax) != USER_PROBE_MARKER || !markers(context) {
            return Err("the system call did not save the task's registers");
        }
        entered = context.instruction_pointer();
        context.set_status(USER_PROBE_REPLY);
        Ok(())
    })?;
    // It checks the reply, clobbers GS and spins until the AP timer fires.
    slice(second, sender, RUN_TIMED, u64::from(TIMER_VECTOR))?;
    edit(|Suspended { context, .. }| {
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
    edit(|Suspended { context, .. }| {
        (context.register(Register::Rax) == USER_PROBE_DONE && markers(context))
            .then_some(())
            .ok_or("the resumed task did not keep its state")
    })?;
    // Resumed after its exit call, it reads a supervisor page.
    slice(first, sender, RUN, PAGE_FAULT)?;
    edit(|Suspended { stop, .. }| {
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

fn edit<T>(
    operation: impl FnOnce(Suspended<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    // SAFETY: `verify` published the entry before any slice ran.
    unsafe { slices::edit(TASK, operation) }
}

/// Start a requested slice of the probe task, or answer a ping.
///
/// # Safety
/// As for [`slices::start`], with the probe task published.
pub(super) unsafe fn command(
    operation: u64,
    cpu: usize,
    kernel_root: u64,
    lapic: &lapic::LocalApic,
) -> u64 {
    match operation {
        PING => cpu as u64,
        // SAFETY: The caller's contract covers the start.
        RUN => unsafe { slices::start(TASK, cpu, kernel_root, lapic, None, |_, _| ()) },
        // SAFETY: The caller's contract covers the start.
        RUN_TIMED => unsafe {
            slices::start(
                TASK,
                cpu,
                kernel_root,
                lapic,
                Some(super::timer_ticks(PREEMPT_TICKS)),
                |_, _| (),
            )
        },
        _ => REJECTED,
    }
}
