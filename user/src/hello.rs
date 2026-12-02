#![no_std]
#![no_main]

use nova_abi::{ipc, user};

core::arch::global_asm!(
    include_str!("hello.S"),
    console = const user::CONSOLE_WRITE_VECTOR,
    invalid_byte = const user::CONSOLE_INVALID_BYTE,
    user_exit = const user::EXIT_VECTOR,
    exit_marker = const user::HELLO_EXIT_MARKER,
    user_ipc = const user::IPC_VECTOR,
    send = const ipc::SEND,
    send_handle = const user::SEND_HANDLE,
    run_service = const user::RUN_SERVICE_VECTOR,
    start_async = const user::START_ASYNC,
    denied = const ipc::DENIED,
    task_control = const user::TASK_CONTROL_VECTOR,
    task_spawn = const user::TASK_SPAWN,
    task_wait = const user::TASK_WAIT,
    hello_executable = const user::EXECUTABLE_HELLO,
    task_denied = const user::TASK_DENIED,
    launch_fault = const cfg!(feature = "launch-fault-probe") as u8,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid-opcode exception terminates the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
