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
    task_console_write = const user::TASK_CONSOLE_WRITE,
    task_invalid_operation = const user::TASK_INVALID_OPERATION,
    task_control = const user::TASK_CONTROL_VECTOR,
    task_spawn = const user::TASK_SPAWN,
    task_wait = const user::TASK_WAIT,
    hello_executable = const user::EXECUTABLE_HELLO,
    task_denied = const user::TASK_DENIED,
    launch_fault = const cfg!(feature = "launch-fault-probe") as u8,
    task_yield = const user::TASK_YIELD,
    health_executable = const user::EXECUTABLE_HEALTH,
    worker_executable = const user::EXECUTABLE_WORKER,
    first_worker_receive = const user::CHILD_IPC_BASE + 3 * user::CHILD_IPC_STRIDE + user::CHILD_REQUEST_RECEIVE,
    task_ok = const user::TASK_OK,
    task_not_found = const user::TASK_NOT_FOUND,
    task_busy = const user::TASK_BUSY,
    task_no_memory = const user::TASK_NO_MEMORY,
    task_bad_argument = const user::TASK_BAD_ARGUMENT,
    task_exited = const user::TASK_EXITED,
    task_faulted = const user::TASK_FAULTED,
    buffers_mode = const user::BUFFERS_MODE,
    buffer_worker_mode = const user::BUFFER_WORKER_MODE,
    buffer_marker = const user::BUFFER_MARKER,
    buffer_create = const user::TASK_BUFFER_CREATE,
    buffer_grant = const user::TASK_BUFFER_GRANT,
    buffer_revoke = const user::TASK_BUFFER_REVOKE,
    buffer_destroy = const user::TASK_BUFFER_DESTROY,
    buffer_query = const user::TASK_BUFFER_QUERY,
    buffer_read = const nova_abi::buffers::READ,
    buffer_write = const nova_abi::buffers::WRITE,
    buffer_max_pages = const nova_abi::buffers::MAX_PAGES,
    window_fill = const (nova_abi::buffers::WINDOW_PAGES - 3) / nova_abi::buffers::MAX_PAGES,
    buffer_detail = const nova_abi::buffers::detail(2, true),
    supervised_exit_marker = const user::HELLO_EXIT_MARKER,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid-opcode exception terminates the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
