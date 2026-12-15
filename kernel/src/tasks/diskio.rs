//! Disk I/O guarantees and limits (ADR 0130). Every call that may reach the
//! data volume's device, made by a task of a domain below the root, is first
//! admitted by the domain tree for the current period. A call that is not
//! admitted is rewound before issuing any transfer. Shared writers may
//! retry at mid-period (ADR 0162). Limit and reservation refusals wait
//! for rollover. A served call that transferred sectors is
//! charged as one request of those sectors to the task's domain and every
//! domain above it.
//!
//! Ownership: the domain tree's I/O counters belong to the runtime, behind
//! the kernel lock. Storage calls run on the BSP, which owns the device, so
//! the device's sector counter only grows during the call it measures.

use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering};

use nova_abi::domains::{IoAdmission, ROOT};
use nova_abi::user;
use nova_hal::{Serial, x86};

use super::{authority::Authority, next_for_bsp, switch_user_frame, with_runtime_mut};

/// The length of `INT imm8`, the instruction of every task call.
const INT_IMM8_LENGTH: u64 = 2;

/// Calls throttled for disk I/O in the running program. Only the BSP adds.
static THROTTLED: AtomicU64 = AtomicU64::new(0);

/// Whether `operation` may reach the data volume's device.
pub(super) fn gated(operation: u64) -> bool {
    matches!(
        operation,
        user::TASK_VFS_OPEN
            | user::TASK_VFS_READ
            | user::TASK_VFS_NEXT
            | user::TASK_VFS_CLOSE
            | user::TASK_VFS_CREATE
            | user::TASK_VFS_WRITE
            | user::TASK_VFS_SEEK
            | user::TASK_VFS_RENAME
            | user::TASK_VFS_REMOVE
            | user::TASK_READ_FILE
            | user::TASK_READ_FILE_AT
            | user::TASK_WRITE_FILE
            | user::TASK_WRITE_FILE_AT
            | user::TASK_REMOVE_FILE
            | user::TASK_RENAME_FILE
            | user::TASK_LIST_FILES
            | user::TASK_STAGE_PACKAGE
            | user::TASK_DESKTOP_THEME
    )
}

/// The domain charged for task `index`'s disk I/O, if it is below the
/// root. Tasks of the root, tasks outside the domain programs and every
/// task without a calibrated TSC are not governed.
fn governed(index: usize) -> Option<usize> {
    with_runtime_mut(|runtime| {
        // Without a measured clock no period ends, so a limit would hold a
        // task forever: disk I/O is then not governed.
        if !runtime.authority(index).contains(Authority::DOMAINS) || crate::cputime::hz() == 0 {
            return None;
        }
        runtime
            .tasks
            .get(index)
            .and_then(|task| task.charge.domain)
            .filter(|&domain| domain != ROOT)
    })
}

/// Admit the gated call that task `index` makes from `context` on the BSP.
/// Return the domain to charge it to, or `Err(())` if the call waits for
/// the next period, in which case `context` now holds the next task's.
pub(super) fn admit(context: &mut x86::UserContext, index: usize) -> Result<Option<usize>, ()> {
    let Some(domain) = governed(index) else {
        return Ok(None);
    };
    let admitted = with_runtime_mut(|runtime| {
        #[cfg(feature = "benchmark")]
        let _admit = nova_hal::metrics::Timer::new(nova_hal::metrics::ADMIT);
        let admission = runtime.domains.admit_io(domain);
        let deferred = admission == IoAdmission::Shared
            && context.operation() == user::TASK_VFS_WRITE
            && crate::cputime::early_io_window(false)
            && runtime.domains.ready_io_reservation(&runtime.tasks);
        match admission {
            IoAdmission::Entitled | IoAdmission::Shared if !deferred => {
                crate::storage::sector_budget(runtime.domains.sector_budget(domain));
                true
            }
            _ => {
                // The call executes again when the task runs next.
                let mut waiting = *context;
                waiting.set_instruction_pointer(waiting.instruction_pointer() - INT_IMM8_LENGTH);
                if !deferred {
                    THROTTLED.fetch_add(1, Ordering::Relaxed);
                }
                runtime.tasks.throttle_io(index, waiting, deferred);
                false
            }
        }
    });
    if admitted {
        return Ok(Some(domain));
    }
    // The BSP runs another task or idles until a retry is due.
    let (slot, root, next) = next_for_bsp().expect("a throttled task keeps the program alive");
    switch_user_frame(context, slot, root, next);
    Err(())
}

/// Charge a served call of `domain` that moved the device's sector count
/// from `before`.
pub(super) fn charge(
    domain: Option<usize>,
    before: u64,
    #[cfg(feature = "period-probe")] bytes: u64,
) {
    let Some(domain) = domain else {
        return;
    };
    crate::storage::sector_budget(u64::MAX);
    let sectors = crate::storage::device_sectors() - before;
    if sectors != 0 {
        with_runtime_mut(|runtime| {
            runtime.domains.charge_io(domain, sectors);
            #[cfg(feature = "period-probe")]
            runtime.domains.write_completed(domain, bytes);
        });
    }
}

/// Reset the program's count of throttled calls.
pub(super) fn begin_program() {
    THROTTLED.store(0, Ordering::Relaxed);
}

/// Report the program's throttled calls, if any domain has a disk I/O
/// setting.
pub(super) fn report(serial: &mut Serial) {
    let throttled = THROTTLED.load(Ordering::Relaxed);
    if throttled != 0 {
        writeln!(
            serial,
            "Disk I/O: calls waited for a period {throttled} times."
        )
        .unwrap();
    }
}

#[cfg(feature = "storage-progress")]
pub(super) fn waits() -> u64 {
    THROTTLED.load(Ordering::Relaxed)
}
