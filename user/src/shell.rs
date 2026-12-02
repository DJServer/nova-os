#![no_std]
#![no_main]

use nova_abi::{ramfs, user};

core::arch::global_asm!(
    include_str!("shell.S"),
    control = const user::TASK_CONTROL_VECTOR,
    console = const user::CONSOLE_WRITE_VECTOR,
    exit = const user::EXIT_VECTOR,
    read_console = const user::TASK_READ_CONSOLE,
    file_name = const user::TASK_FILE_NAME,
    console_error = const user::TASK_CONSOLE_ERROR,
    spawn = const user::TASK_SPAWN,
    wait = const user::TASK_WAIT,
    exited = const user::TASK_EXITED,
    failed = const user::TASK_FAILED,
    faulted = const user::TASK_FAULTED,
    invalid_executable = const user::TASK_INVALID_EXECUTABLE,
    file_limit = const ramfs::MAX_FILES,
    name_limit = const ramfs::MAX_NAME,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid opcode terminates only the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
