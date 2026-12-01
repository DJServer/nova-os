use core::fmt::Write;
use nova_abi::ipc::{Capability, Mailbox, Reply, Right};
use nova_hal::Serial;

use crate::{paging::TASK_COUNT, tasks};

pub const SEND_HANDLE: u64 = 0x10;
pub const RECEIVE_HANDLE: u64 = 0x20;
pub const MESSAGE: u64 = 0x4e4f564149504331;

const CAPABILITIES: [Capability; TASK_COUNT] = [
    Capability {
        handle: SEND_HANDLE,
        right: Right::Send,
    },
    Capability {
        handle: RECEIVE_HANDLE,
        right: Right::Receive,
    },
];

// The BSP owns the mailbox. Both the interrupt-gate handler and task-exit
// path run with maskable interrupts disabled.
static mut MAILBOX: Mailbox = Mailbox::new();

pub fn close(task: usize) {
    let mailbox = &raw mut MAILBOX;
    // SAFETY: Task exit is serialized with IPC calls on the sole active CPU.
    unsafe { (&mut *mailbox).close(CAPABILITIES[task].right) };
}

#[unsafe(no_mangle)]
extern "C" fn nova_ipc_handler(
    operation: u64,
    handle: u64,
    value: u64,
    saved_cs: u64,
    frame_rsp: u64,
) -> Reply {
    assert_eq!(saved_cs & 3, 3);
    let (task, _) = tasks::current_task(frame_rsp);
    let mailbox = &raw mut MAILBOX;
    // SAFETY: The DPL-3 interrupt gate serializes the sole CPU's mailbox accesses.
    let reply = unsafe { (&mut *mailbox).call(CAPABILITIES[task], operation, handle, value) };
    // SAFETY: The sole CPU owns the UART, and the interrupt gate masks interrupts.
    let mut serial = unsafe { Serial::init() };
    let _ = writeln!(
        serial,
        "IPC: task={} op={operation} status={} value=0x{:x}",
        task + 1,
        reply.status,
        reply.value
    );
    reply
}
