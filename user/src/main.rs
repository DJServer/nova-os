#![no_std]
#![no_main]

use core::panic::PanicInfo;
use nova_abi::{ipc, user};

core::arch::global_asm!(
    include_str!("user.S"),
    kernel_read = const cfg!(feature = "user-kernel-read-probe") as u8,
    text_write = const cfg!(feature = "user-text-write-probe") as u8,
    data_execute = const cfg!(feature = "user-data-execute-probe") as u8,
    fpu = const cfg!(feature = "user-fpu-probe") as u8,
    scheduler = const cfg!(feature = "scheduler-probe") as u8,
    multi_service = const !cfg!(any(
        feature = "sync-ipc-probe",
        feature = "user-fpu-probe",
        feature = "service-fault-probe",
        feature = "service-restart-probe",
        feature = "ipc-wait-probe",
        feature = "ipc-wait-fault-probe",
        feature = "ipc-wait-cancel-probe"
    )) as u8,
    multi_fault = const cfg!(feature = "multi-service-probe") as u8,
    sync = const cfg!(any(feature = "sync-ipc-probe", feature = "user-fpu-probe")) as u8,
    wait_peer = const cfg!(any(feature = "ipc-wait-probe", feature = "ipc-wait-cancel-probe")) as u8,
    wait_fault = const cfg!(feature = "ipc-wait-fault-probe") as u8,
    wait_cancel = const cfg!(feature = "ipc-wait-cancel-probe") as u8,
    service_fault = const cfg!(feature = "service-fault-probe") as u8,
    service_restart = const cfg!(feature = "service-restart-probe") as u8,
    user_exit = const user::EXIT_VECTOR,
    ap_probe_mode = const nova_abi::smp::USER_PROBE_MODE,
    ap_probe_marker = const nova_abi::smp::USER_PROBE_MARKER,
    ap_probe_reply = const nova_abi::smp::USER_PROBE_REPLY,
    ap_probe_done = const nova_abi::smp::USER_PROBE_DONE,
    ap_probe_fault = const nova_abi::smp::USER_PROBE_FAULT_ADDRESS,
    queue_mode = const nova_abi::smp::USER_QUEUE_MODE,
    queue_marker = const nova_abi::smp::USER_QUEUE_MARKER,
    console_write = const user::CONSOLE_WRITE_VECTOR,
    task_control = const user::TASK_CONTROL_VECTOR,
    increment_mode = const user::INCREMENT_MODE,
    launcher_mode = const user::LAUNCHER_MODE,
    init_mode = const user::INIT_MODE,
    health_mode = const user::HEALTH_SERVICE_MODE,
    worker_mode = const user::WORKER_SERVICE_MODE,
    task_spawn = const user::TASK_SPAWN,
    task_wait = const user::TASK_WAIT,
    task_yield = const user::TASK_YIELD,
    task_grant_ipc = const user::TASK_GRANT_IPC,
    child_request_send = const user::CHILD_REQUEST_SEND,
    child_request_receive = const user::CHILD_REQUEST_RECEIVE,
    child_reply_send = const user::CHILD_REPLY_SEND,
    child_reply_receive = const user::CHILD_REPLY_RECEIVE,
    first_worker_receive = const user::CHILD_IPC_BASE + 3 * user::CHILD_IPC_STRIDE + user::CHILD_REQUEST_RECEIVE,
    hello_executable = const user::EXECUTABLE_HELLO,
    health_executable = const user::EXECUTABLE_HEALTH,
    worker_executable = const user::EXECUTABLE_WORKER,
    task_ok = const user::TASK_OK,
    task_denied = const user::TASK_DENIED,
    task_not_found = const user::TASK_NOT_FOUND,
    task_busy = const user::TASK_BUSY,
    task_invalid_operation = const user::TASK_INVALID_OPERATION,
    task_exited = const user::TASK_EXITED,
    task_faulted = const user::TASK_FAULTED,
    supervised_exit_marker = const user::HELLO_EXIT_MARKER,
    child_outcome = const if cfg!(feature = "launch-fault-probe") {
        user::TASK_FAULTED
    } else {
        user::TASK_EXITED
    },
    user_ipc = const user::IPC_VECTOR,
    run_service = const user::RUN_SERVICE_VECTOR,
    dispatch = const user::DISPATCH,
    restart = const user::RESTART,
    start_async = const user::START_ASYNC,
    send = const ipc::SEND,
    receive = const ipc::RECEIVE,
    receive_wait = const ipc::RECEIVE_WAIT,
    ok = const ipc::OK,
    denied = const ipc::DENIED,
    full = const ipc::FULL,
    empty = const ipc::EMPTY,
    closed = const ipc::CLOSED,
    would_block = const ipc::WOULD_BLOCK,
    send_handle = const user::SEND_HANDLE,
    receive_handle = const user::RECEIVE_HANDLE,
    reply_send_handle = const user::REPLY_SEND_HANDLE,
    reply_receive_handle = const user::REPLY_RECEIVE_HANDLE,
    request = const 41,
    expected_reply = const 42,
    generation_stride = const user::GENERATION_STRIDE,
    service_stride = const user::SERVICE_HANDLE_STRIDE,
    retry_request = const 99,
    retry_reply = const 100,
);

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: A user exception deliberately terminates this task on panic.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
