use core::fmt::Write;
use nova_abi::{
    ipc::{Capability, DENIED, EMPTY, Mailbox, OK, RECEIVE_WAIT, Reply, Right, SEND, WOULD_BLOCK},
    user::{
        GENERATION_STRIDE, RECEIVE_HANDLE, REPLY_RECEIVE_HANDLE, REPLY_SEND_HANDLE, SEND_HANDLE,
        SERVICE_HANDLE_STRIDE,
    },
};
use nova_hal::{Serial, x86};

use crate::tasks::{self, SERVICE_COUNT};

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

const CAPABILITIES: [[Binding; 2]; 2] = [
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
    live: [bool; 2],
}

impl Connection {
    const fn new(active: bool) -> Self {
        Self {
            generation: 1,
            mailboxes: [Mailbox::new(), Mailbox::new()],
            live: [active; 2],
        }
    }

    fn binding(&self, task: usize, handle: u64) -> Option<Binding> {
        let role = task % 2;
        if !self.live[role] {
            return None;
        }
        let offset = (self.generation - 1) * GENERATION_STRIDE
            + tasks::service_group(task) as u64 * SERVICE_HANDLE_STRIDE;
        CAPABILITIES[role]
            .iter()
            .copied()
            .find(|binding| binding.capability.handle + offset == handle)
    }

    fn wake_receiver(&mut self, sender: usize, mailbox: usize, serial: &mut Serial) {
        let receiver = tasks::peer(sender);
        let role = receiver % 2;
        if !self.live[role] {
            return;
        }
        let id = mailbox_id(sender, mailbox);
        let reply = tasks::wake_ipc(receiver, id, || {
            let capability = CAPABILITIES[role]
                .iter()
                .find(|b| b.mailbox == mailbox && matches!(b.capability.right, Right::Receive))
                .expect("waiter has no receive capability")
                .capability;
            self.mailboxes[mailbox].call(capability, RECEIVE_WAIT, capability.handle, 0)
        });
        if let Some(reply) = reply {
            writeln!(
                serial,
                "IPC wake: task={} mailbox={id} status={} value=0x{:x}",
                receiver + 1,
                reply.status,
                reply.value
            )
            .unwrap();
        }
    }
}

fn mailbox_id(task: usize, mailbox: usize) -> usize {
    2 * tasks::service_group(task) + mailbox
}

// The BSP serializes connection and waiter changes with interrupts masked.
static mut CONNECTIONS: [Connection; SERVICE_COUNT] =
    [const { Connection::new(false) }; SERVICE_COUNT];

/// # Safety
/// Run on the BSP with interrupts masked and no live user tasks or saved frames.
pub unsafe fn reset(active_pairs: usize) {
    assert!(active_pairs <= SERVICE_COUNT);
    let connections = core::array::from_fn(|pair| Connection::new(pair < active_pairs));
    // SAFETY: Startup exclusively owns the connections before tasks are published.
    unsafe { (&raw mut CONNECTIONS).write(connections) }
}

pub fn generation(task: usize) -> u64 {
    let states = &raw const CONNECTIONS;
    // SAFETY: The BSP serializes this read with connection changes.
    unsafe { (&*states)[tasks::service_group(task)].generation }
}

pub fn restart(task: usize) -> u64 {
    let states = &raw mut CONNECTIONS;
    // SAFETY: Only the BSP can replace a finished connection, with interrupts masked.
    let states = unsafe { &mut *states };
    let state = &mut states[tasks::service_group(task)];
    assert_eq!(state.generation, 1);
    assert_eq!(state.live, [true, false]);
    state.mailboxes = [Mailbox::new(), Mailbox::new()];
    state.generation = 2;
    state.live[1] = true;
    state.generation
}

pub fn revoke(task: usize, serial: &mut Serial) {
    let states = &raw mut CONNECTIONS;
    // SAFETY: Task exit is serialized with IPC calls on the sole active CPU.
    let states = unsafe { &mut *states };
    let state = &mut states[tasks::service_group(task)];
    let role = task % 2;
    assert!(state.live[role]);
    state.live[role] = false;
    writeln!(
        serial,
        "IPC revoke: task={} generation={}",
        task + 1,
        state.generation
    )
    .unwrap();
    for binding in CAPABILITIES[role] {
        let right = binding.capability.right;
        state.mailboxes[binding.mailbox].close(right);
        if matches!(right, Right::Send) {
            state.wake_receiver(task, binding.mailbox, serial);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn nova_ipc_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (task, _) = tasks::current_task((context as *mut x86::UserContext).addr() as u64);
    #[cfg(feature = "serial-console")]
    if tasks::route_child_ipc(task, context) {
        return;
    }
    // Service connections exist only between fixed task slots; a task in a
    // paged slot (ADR 0103) has none.
    if task >= tasks::TASK_COUNT {
        context.set_ipc_reply(Reply::status(DENIED));
        return;
    }
    let operation = context.operation();
    let (handle, value) = context.arguments();
    let states = &raw mut CONNECTIONS;
    // SAFETY: The interrupt gate serializes the sole CPU's connection accesses.
    let states = unsafe { &mut *states };
    let state = &mut states[tasks::service_group(task)];
    let binding = if tasks::has_service_access() {
        state.binding(task, handle)
    } else {
        None
    };
    let mut reply = binding.map_or(Reply::status(DENIED), |binding| {
        state.mailboxes[binding.mailbox].call(
            binding.capability,
            operation,
            binding.capability.handle,
            value,
        )
    });
    // SAFETY: The sole CPU owns the UART, and the interrupt gate masks interrupts.
    let mut serial = unsafe { Serial::init() };
    if operation == RECEIVE_WAIT && reply.status == EMPTY {
        let mailbox = binding.expect("empty receive without a binding").mailbox;
        if tasks::block_for_ipc(task, mailbox_id(task, mailbox), context, &mut serial) {
            return;
        }
        reply = Reply::status(WOULD_BLOCK);
    }
    context.set_ipc_reply(reply);
    let _ = writeln!(
        serial,
        "IPC: task={} op={operation} status={} value=0x{:x}",
        task + 1,
        reply.status,
        reply.value
    );
    if operation == SEND && reply.status == OK {
        let mailbox = binding.expect("successful send without a binding").mailbox;
        state.wake_receiver(task, mailbox, &mut serial);
    }
}
