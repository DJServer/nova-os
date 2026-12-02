use core::fmt::Write;
use nova_abi::ipc::{Capability, DENIED, Mailbox, Reply, Right};
use nova_hal::Serial;

use crate::{paging::TASK_COUNT, tasks};

pub const SEND_HANDLE: u64 = 0x10;
pub const RECEIVE_HANDLE: u64 = 0x20;
pub const REPLY_SEND_HANDLE: u64 = 0x30;
pub const REPLY_RECEIVE_HANDLE: u64 = 0x40;
pub const REQUEST: u64 = 41;
pub const EXPECTED_REPLY: u64 = 42;

#[derive(Clone, Copy)]
struct Binding {
    mailbox: usize,
    capability: Capability,
}

impl Binding {
    const fn new(mailbox: usize, handle: u64, right: Right) -> Self {
        Self {
            mailbox,
            capability: Capability { handle, right },
        }
    }
}

const CAPABILITIES: [[Binding; 2]; TASK_COUNT] = [
    [
        Binding::new(0, SEND_HANDLE, Right::Send),
        Binding::new(1, REPLY_RECEIVE_HANDLE, Right::Receive),
    ],
    [
        Binding::new(0, RECEIVE_HANDLE, Right::Receive),
        Binding::new(1, REPLY_SEND_HANDLE, Right::Send),
    ],
];

// The BSP owns both mailboxes. Both the interrupt-gate handler and task-exit
// path run with maskable interrupts disabled.
static mut MAILBOXES: [Mailbox; 2] = [Mailbox::new(), Mailbox::new()];

pub fn close(task: usize) {
    let mailboxes = &raw mut MAILBOXES;
    // SAFETY: Task exit is serialized with IPC calls on the sole active CPU.
    let mailboxes = unsafe { &mut *mailboxes };
    for binding in CAPABILITIES[task] {
        mailboxes[binding.mailbox].close(binding.capability.right);
    }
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
    let reply = if let Some(binding) = CAPABILITIES[task]
        .iter()
        .find(|binding| binding.capability.handle == handle)
    {
        let mailboxes = &raw mut MAILBOXES;
        // SAFETY: The interrupt gate serializes the sole CPU's mailbox accesses.
        unsafe {
            (&mut *mailboxes)[binding.mailbox].call(binding.capability, operation, handle, value)
        }
    } else {
        Reply {
            status: DENIED,
            value: 0,
        }
    };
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
