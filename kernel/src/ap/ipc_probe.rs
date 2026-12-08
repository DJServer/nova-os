//! Exchange IPC messages between tasks that run on application processors.
//!
//! The batch pairs each client task with an echo task over one channel. The
//! client sends a counter and waits for the echo's reply; the echo waits for
//! each word and sends it back incremented, until the client's exit closes
//! the channel. Every call is served by the AP that ran the slice, and a
//! receive that must wait parks its task until the peer's send or exit
//! queues it again. See ADR 0110.

use core::fmt::Write;
use nova_abi::{
    FrameAllocator,
    smp::{CpuMask, USER_IPC_MARKER, USER_IPC_MODE, USER_IPC_ROUNDS},
    user::EXIT_VECTOR,
};
use nova_hal::x86::Register;

use super::{
    ReadyAp,
    queue_probe::{self, Batch, IpcOutcomes},
    slices,
};
use crate::paging::{FrameWindow, TaskTemplate};

pub(crate) fn verify(
    ap: &ReadyAp,
    template: &TaskTemplate<'_>,
    allocator: &mut FrameAllocator<'_>,
    window: &mut FrameWindow,
    output: &mut impl Write,
) {
    let batch = match queue_probe::launch(ap, template, allocator, window, USER_IPC_MODE, 0) {
        Ok(batch) => batch,
        Err(reason) => {
            writeln!(output, "AP IPC: skipped ({reason}).").unwrap();
            return;
        }
    };
    let result = queue_probe::wait(&batch, |_| Err("an IPC task made a forwarded call"))
        .and_then(|outcomes| Ok((check(&batch, &outcomes.ipc)?, outcomes.ipc)));
    let (cpus, ipc) = match result {
        Ok(summary) => summary,
        Err(reason) => {
            queue_probe::keep(&batch, allocator);
            writeln!(output, "AP IPC: kept the tasks reserved ({reason}).").unwrap();
            return;
        }
    };
    let pairs = batch.count / 2;
    let frames = queue_probe::reclaim(batch, allocator, window);
    writeln!(
        output,
        "AP IPC: {pairs} pairs exchanged {} messages on {} APs; {} receives parked and {} woken, {} on another CPU; {} receivers saw the sender's exit; {frames} frames reclaimed.",
        ipc.messages,
        cpus.count(),
        ipc.parks,
        ipc.wakes,
        ipc.remote_wakes,
        ipc.closed,
    )
    .unwrap();
}

/// Check every task's exit and the batch's IPC totals, and return the APs
/// that ran the tasks.
fn check(batch: &Batch, ipc: &IpcOutcomes) -> Result<CpuMask, &'static str> {
    let mut used = CpuMask::EMPTY;
    for id in batch.ids() {
        // SAFETY: `launch` published every entry it queued.
        let cpus = unsafe {
            slices::edit(id, |task| {
                let expected = USER_IPC_MARKER ^ id as u64;
                (task.stop.vector == EXIT_VECTOR
                    && task.context.register(Register::Rax) == expected)
                    .then_some(task.cpus)
                    .ok_or("a task finished with the wrong state")
            })
        }?;
        used |= queue_probe::ap_cpus(cpus)?;
    }
    let pairs = batch.count / 2;
    // Each pair's client and echo task both send every round.
    if ipc.messages != batch.count * USER_IPC_ROUNDS as usize {
        return Err("the messages did not match the rounds");
    }
    if ipc.parks == 0 || ipc.wakes != ipc.parks {
        return Err("a parked receive was not woken exactly once");
    }
    if ipc.closed != pairs {
        return Err("a receiver did not see its sender's exit");
    }
    Ok(used)
}
