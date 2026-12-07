//! The display grant: one shell child, spawned with `run-desktop`, may map the
//! framebuffer and read PS/2 input. The BSP owns the grant as part of the
//! runtime, and the console suspends its screen output while a task holds
//! it. Retirement ends the grant: the task's root, which held the only
//! user mapping of the framebuffer, is scrubbed, and the console repaints.
//! See ADR 0085.

use core::fmt::Write;
use nova_abi::{
    framebuffer::Layout,
    user::{TASK_BUSY, TASK_DENIED, TASK_NOT_FOUND, TASK_PLATFORM_UNAVAILABLE},
};
use nova_hal::Serial;

use super::{Runtime, children, enter_bootstrap_root, switch_tracked_root, with_runtime_mut};

/// Map the framebuffer into the caller and give it the screen and input.
/// Return the first pixel's address and the packed layout.
pub(super) fn attach(
    serial: &mut Serial,
    index: usize,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    children::check_display_access(index)?;
    let mapping = super::with_runtime(|runtime| {
        if runtime.display_owner.is_some() {
            return Err(TASK_BUSY);
        }
        runtime.programs.display.ok_or(TASK_PLATFORM_UNAVAILABLE)
    })?;
    crate::console::claim_display()?;
    enter_bootstrap_root();
    let result: Result<u64, u64> = with_runtime_mut(|runtime| {
        let address = runtime
            .tasks
            .space_mut(index)
            .expect("display child is live")
            .attach_display(&mut runtime.programs.window, &mapping)?;
        runtime.display_owner = Some(index);
        Ok(address)
    });
    switch_tracked_root(caller_root);
    let address = result.inspect_err(|_| crate::console::release_display())?;
    let layout = Layout::from_description(mapping.description).expect("boot validated the layout");
    writeln!(
        serial,
        "Display attach: task={} address=0x{address:x} {}x{}",
        index + 1,
        layout.width(),
        layout.height()
    )
    .unwrap();
    Ok((address, mapping.description))
}

/// Return the owner's next input event.
pub(super) fn read_input(index: usize) -> Result<u64, u64> {
    if super::with_runtime(|runtime| runtime.display_owner) != Some(index) {
        return Err(TASK_DENIED);
    }
    crate::console::read_input().ok_or(TASK_NOT_FOUND)
}

/// End the grant of a task that just retired. Its root, and with it the
/// framebuffer mapping, was already scrubbed.
pub(super) fn retire(runtime: &mut Runtime, serial: &mut Serial, index: usize) {
    if runtime.display_owner == Some(index) {
        runtime.display_owner = None;
        crate::console::release_display();
        writeln!(serial, "Display release: task={}", index + 1).unwrap();
    }
}
