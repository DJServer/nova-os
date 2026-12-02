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
pub const GENERATION_STRIDE: u64 = 0x100;
pub const RETRY_REQUEST: u64 = 99;
pub const RETRY_REPLY: u64 = 100;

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

struct Connection {
    generation: u64,
    mailboxes: [Mailbox; 2],
}

// The BSP serializes access to the generation and mailboxes with interrupts masked.
static mut CONNECTION: Connection = Connection {
    generation: 1,
    mailboxes: [Mailbox::new(), Mailbox::new()],
};

pub fn generation() -> u64 {
    let state = &raw const CONNECTION;
    // SAFETY: The BSP serializes this read with connection changes.
    unsafe { (*state).generation }
}

pub fn restart() -> u64 {
    let state = &raw mut CONNECTION;
    // SAFETY: Only the BSP can replace a finished connection, with interrupts masked.
    let state = unsafe { &mut *state };
    assert_eq!(state.generation, 1);
    state.mailboxes = [Mailbox::new(), Mailbox::new()];
    state.generation = 2;
    state.generation
}

pub fn close(task: usize) {
    let state = &raw mut CONNECTION;
    // SAFETY: Task exit is serialized with IPC calls on the sole active CPU.
    let state = unsafe { &mut *state };
    for binding in CAPABILITIES[task] {
        state.mailboxes[binding.mailbox].close(binding.capability.right);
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
    let state = &raw mut CONNECTION;
    // SAFETY: The interrupt gate serializes the sole CPU's connection accesses.
    let state = unsafe { &mut *state };
    let offset = (state.generation - 1) * GENERATION_STRIDE;
    let reply = if let Some(binding) = CAPABILITIES[task]
        .iter()
        .find(|binding| binding.capability.handle + offset == handle)
    {
        state.mailboxes[binding.mailbox].call(
            binding.capability,
            operation,
            binding.capability.handle,
            value,
        )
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
