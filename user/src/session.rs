//! The desktop session's init: the first task of `run desktop`. It starts
//! the desktop server as a session leader, waits for it, and restarts it
//! when it faults or asks for a fresh start, up to
//! `DESKTOP_RESTART_LIMIT` times; then it reports the failure and the
//! console returns to its prompt (docs/adr/kernel-desktop-session-init.md).

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_abi::user::{
    DESKTOP_EXIT_FAILED, DESKTOP_EXIT_RETRY, DESKTOP_RESTART_LIMIT, TASK_EXITED, TASK_FAILED,
    TASK_FAULTED,
};
use nova_user::{
    console::Console,
    display,
    process::{self, Args},
};

nova_user::entry!(main);

fn main(_args: Args<'_>) -> u64 {
    let mut restarts = 0;
    loop {
        let id = match display::spawn_desktop_session() {
            Ok(id) => id,
            Err(status) => {
                let _ = write!(Console, "\nDesktop server unavailable: status={status}.\n");
                return DESKTOP_EXIT_FAILED;
            }
        };
        let failure = match display::wait_child(id) {
            Ok((TASK_FAULTED, _)) => "faulted",
            Ok((TASK_FAILED, DESKTOP_EXIT_RETRY)) => "reported a recoverable error",
            // A clean close, or an error the server reported itself: the
            // console reports it as the session's own status.
            Ok((TASK_EXITED, _)) => return 0,
            Ok((TASK_FAILED, status)) => return status,
            Ok((outcome, _)) => {
                let _ = write!(Console, "\nDesktop server ended: outcome={outcome}.\n");
                return DESKTOP_EXIT_FAILED;
            }
            Err(status) => {
                let _ = write!(Console, "\nDesktop wait failed: status={status}.\n");
                return DESKTOP_EXIT_FAILED;
            }
        };
        if restarts == DESKTOP_RESTART_LIMIT {
            let _ = write!(Console, "\nDesktop {failure} and could not restart.\n");
            return DESKTOP_EXIT_FAILED;
        }
        restarts += 1;
        let _ = write!(
            Console,
            "\nDesktop {failure}; restarting ({restarts} of {DESKTOP_RESTART_LIMIT}).\n"
        );
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(DESKTOP_EXIT_FAILED)
}
