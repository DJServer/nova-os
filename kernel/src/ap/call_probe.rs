//! Serve system calls from tasks that run on application processors.
//!
//! Each queued task yields, writes a console line byte by byte, writes one
//! invalid byte and asks to spawn a program. The AP that ran the slice serves
//! the yield and denies the spawn while it owns the task. It hands each
//! console write to the BSP, which owns the UART: the BSP validates the byte,
//! assembles the task's line and returns the status before it queues the
//! task again. See ADR 0082.

use core::fmt::Write;
use nova_abi::{
    FrameAllocator,
    ipc::OK,
    smp::{
        ConsoleLine, CpuMask, USER_CALLS_MARKER, USER_CALLS_MODE, USER_CALLS_TEXT,
        USER_CALLS_YIELDS,
    },
    user::{CONSOLE_INVALID_BYTE, EXIT_VECTOR, console_byte},
};
use nova_hal::x86::Register;

use super::{
    ReadyAp,
    queue_probe::{self, Batch, MAX_TASKS, Outcomes},
    slices,
};
use crate::paging::{FrameWindow, TaskTemplate};

/// Room for the text, a decimal identifier and slack for a garbled line.
const LINE: usize = 32;
/// Console writes per task: the text, one digit, a newline and an invalid byte.
const WRITES: usize = USER_CALLS_TEXT.len() + 3;
/// Calls per task that end a slice: yields, writes, the spawn and the exit.
const CALLS: usize = USER_CALLS_YIELDS as usize + WRITES + 2;

/// Forwarded console writes the BSP served for one batch.
#[derive(Default)]
struct Console {
    writes: usize,
    rejected: usize,
    /// Lines that matched their task's expected text.
    lines: usize,
    garbled: bool,
}

pub(crate) fn verify(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let batch = match queue_probe::launch(ap, template, allocator, window, USER_CALLS_MODE, 0) {
        Ok(batch) => batch,
        Err(reason) => {
            writeln!(output, "AP system calls: skipped ({reason}).").unwrap();
            return;
        }
    };
    let mut lines = [const { ConsoleLine::<LINE>::new() }; MAX_TASKS];
    let mut console = Console::default();
    let result = queue_probe::wait(&batch, |id| {
        // SAFETY: `launch` published the task, and the AP that forwarded it
        // released execution before queueing it for the BSP.
        let byte = unsafe {
            slices::edit(id, |task| {
                let byte = console_byte(task.context.first_argument());
                task.context.set_status(if byte.is_some() {
                    OK
                } else {
                    CONSOLE_INVALID_BYTE
                });
                Ok(byte)
            })
        }?;
        console.writes += 1;
        let Some(byte) = byte else {
            console.rejected += 1;
            return Ok(());
        };
        if let Some(text) = lines[id - queue_probe::FIRST].push(byte) {
            let digit = [b'0' + id as u8];
            if text.as_bytes().strip_prefix(USER_CALLS_TEXT) == Some(&digit[..]) {
                console.lines += 1;
            } else {
                console.garbled = true;
            }
            writeln!(output, "AP task {id} console: {text}").unwrap();
        }
        Ok(())
    })
    .and_then(|outcomes| {
        check(&batch, &outcomes, &console)?;
        Ok(outcomes)
    });
    let (outcomes, cpus) = match result.and_then(|outcomes| Ok((outcomes, cpus(&batch)?))) {
        Ok(summary) => summary,
        Err(reason) => {
            queue_probe::keep(&batch, allocator);
            writeln!(
                output,
                "AP system calls: kept the tasks reserved ({reason})."
            )
            .unwrap();
            return;
        }
    };
    let count = batch.count;
    let frames = queue_probe::reclaim(batch, allocator, window);
    writeln!(
        output,
        "AP system calls: {count} tasks on {} APs; the APs served {} yields and denied {} spawns; the BSP served {} console writes and rejected {}; {} slices interrupted; {frames} frames reclaimed.",
        cpus.count(),
        outcomes.yields,
        outcomes.denials,
        console.writes,
        console.rejected,
        outcomes.interrupted,
    )
    .unwrap();
}

/// Check every task's exit and the batch's totals.
fn check(batch: &Batch, outcomes: &Outcomes, console: &Console) -> Result<(), &'static str> {
    let count = batch.count;
    let mut slices = 0;
    for id in batch.ids() {
        // SAFETY: `launch` published every entry it queued.
        slices += unsafe {
            slices::edit(id, |task| {
                let expected = USER_CALLS_MARKER ^ id as u64;
                (task.stop.vector == EXIT_VECTOR
                    && task.context.register(Register::Rax) == expected)
                    .then_some(task.slices as usize)
                    .ok_or("a task finished with the wrong state")
            })
        }?;
    }
    if console.garbled || console.lines != count {
        return Err("a console line was garbled");
    }
    if outcomes.yields != count * USER_CALLS_YIELDS as usize
        || outcomes.denials != count
        || console.writes != count * WRITES
        || console.rejected != count
    {
        return Err("the calls did not match the tasks");
    }
    if slices != count * CALLS + outcomes.interrupted {
        return Err("a slice ended without a call");
    }
    Ok(())
}

/// The APs that ran the batch's tasks.
fn cpus(batch: &Batch) -> Result<CpuMask, &'static str> {
    let mut used = CpuMask::EMPTY;
    for id in batch.ids() {
        // SAFETY: `launch` published every entry it queued.
        used |= queue_probe::ap_cpus(unsafe { slices::edit(id, |task| Ok(task.cpus)) }?)?;
    }
    Ok(used)
}
