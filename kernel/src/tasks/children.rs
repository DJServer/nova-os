use core::{fmt::Write, mem};

use nova_abi::{
    args::{InitialStack, MAX_ARGUMENT_BYTES},
    ipc::{DENIED, OK, Reply, SEND},
    objects::MAX_TASKS,
    ramfs::{MAX_NAME, valid_name},
    storage::{
        files::{MAX_FILE_READ_CHUNK, MAX_FILE_TEXT, MAX_FILE_WRITE_CHUNK},
        installed::MAX_LIST_BYTES as LEGACY_PACKAGE_LIST_BYTES,
        listing::{Listing, MAX_LIST_BYTES},
        vfs_packages::MAX_LIST_BYTES as PACKAGE_LIST_BYTES,
    },
    user::{
        BUFFER_WORKER_MODE, EXECUTABLE_HEALTH, EXECUTABLE_HELLO, EXECUTABLE_WORKER,
        HEALTH_SERVICE_MODE, PACKAGE_INSTALL, PACKAGE_LIST, PACKAGE_REMOVE, PACKAGE_UPDATE,
        STACK_TOP, TASK_BAD_ARGUMENT, TASK_BUFFER_CREATE, TASK_BUFFER_DESTROY, TASK_BUFFER_GRANT,
        TASK_BUFFER_REVOKE, TASK_BUFFER_TOO_SMALL, TASK_BUSY, TASK_CANCEL, TASK_CANCELLED,
        TASK_CLOSE_INPUT, TASK_CONSOLE_ERROR, TASK_DENIED, TASK_EXITED, TASK_FAILED, TASK_FAULTED,
        TASK_FILE_MISSING, TASK_FILE_NAME, TASK_FILE_TOO_LONG, TASK_GRANT_IPC,
        TASK_INVALID_FILE_NAME, TASK_INVALID_OPERATION, TASK_NETWORK_TIMEOUT, TASK_NO_MEMORY,
        TASK_NOT_FOUND, TASK_OK, TASK_PACKAGE, TASK_READ_CONSOLE, TASK_READ_FILE,
        TASK_READ_FILE_AT, TASK_READ_OUTPUT, TASK_REMOVE_FILE, TASK_RENAME_FILE, TASK_SPAWN,
        TASK_SPAWN_ARGS, TASK_SPAWN_DISK, TASK_SPAWN_DISPLAY, TASK_SPAWN_FILE_WRITER,
        TASK_SPAWN_PACKAGE, TASK_SPAWN_REPOSITORY, TASK_SPAWN_TCP, TASK_SPAWN_UDP, TASK_STORAGE,
        TASK_TCP_CLOSE, TASK_TCP_CLOSED, TASK_TCP_EXCHANGE, TASK_TCP_FINISH, TASK_TCP_OPEN,
        TASK_TCP_READ, TASK_TCP_WRITE, TASK_WAIT, TASK_WAIT_DETAIL, TASK_WRITE_FILE,
        TASK_WRITE_FILE_AT, TASK_WRITE_INPUT, TCP_MAX_PAYLOAD, UDP_MAX_PAYLOAD, UserRange,
        WORKER_SERVICE_MODE,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Program, authority::Authority, reclaim_locked, report_snapshot, switch_tracked_root,
    with_bootstrap, with_runtime, with_runtime_mut,
};

mod channel;
mod repository;
use channel::Grant;

pub(super) const PARENT_SLOT: usize = 0;
/// Children of the other programs that use fixed slots.
const CHILD_CAPACITY: usize = 2;
/// The desktop server's clients, one per window, in paged slots
/// (docs/adr/kernel-task-pool.md).
const DESKTOP_CHILDREN: usize = nova_abi::desktop::WINDOWS;
/// Programs that one child running as a parent, the desktop's Terminal,
/// runs at a time (docs/adr/kernel-session-parents.md).
const NESTED_CHILDREN: usize = 1;
/// Output buffers for the programs of nested parents: one per window.
const OUTPUTS: usize = nova_abi::desktop::WINDOWS;
const OUTPUT_BYTES: usize = nova_abi::user::CHILD_OUTPUT_BYTES;
const INPUT_BYTES: usize = nova_abi::user::CHILD_INPUT_BYTES;
/// The internal result of a call that cannot finish yet: its output ring is
/// full, or its input empty. The call executes again later; no task sees
/// this status.
pub(super) const RETRY: u64 = u64::MAX;
const FIRST_CHILD_SLOT: usize = 1;
const _: () = assert!(FIRST_CHILD_SLOT + CHILD_CAPACITY <= super::TASK_COUNT);
/// Children of the domain supervisor, in paged slots above the fixed ones
/// (ADR 0103).
const PAGED_CHILDREN: usize = MAX_TASKS - super::TASK_COUNT;
const _: () = assert!(DESKTOP_CHILDREN <= PAGED_CHILDREN);

/// What a parent may start, from its own authority rather than from the
/// program it belongs to or its slot (docs/adr/kernel-session-roles.md).
#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Shell,
    Desktop,
    /// The desktop's Terminal: a parent that is not a session's leader.
    Terminal,
    /// A domain supervisor.
    Supervisor,
    Manager,
    /// The desktop session's init, which starts the desktop server.
    Session,
    /// A probe program's first task, whose policy its program names.
    Probe(Program),
}

fn role(runtime: &super::Runtime, caller: usize) -> Role {
    let authority = runtime.authority(caller);
    if authority.contains(Authority::MANAGER) {
        Role::Manager
    } else if authority.contains(Authority::SESSIONS) {
        Role::Session
    } else if authority.contains(Authority::SHELL) {
        Role::Shell
    } else if authority.contains(Authority::DESKTOP) {
        Role::Desktop
    } else if !authority.contains(Authority::LEADER) {
        Role::Terminal
    } else if authority.contains(Authority::DOMAINS) {
        Role::Supervisor
    } else {
        Role::Probe(runtime.program)
    }
}

fn is_leader(runtime: &super::Runtime, caller: usize) -> bool {
    runtime.authority(caller).contains(Authority::LEADER)
}

/// Whether `program`'s children use paged slots: the domain supervisor's
/// (ADR 0103) and the desktop server's.
fn uses_paged_children(program: Program) -> bool {
    program.supervises_domains() || program == Program::Desktop
}

/// Maximum children whose records and task quota a program may use.
pub(super) fn capacity(program: Program) -> usize {
    match program {
        // Each window's client may run one program of its own.
        // The server, its clients and the program each window's client runs.
        Program::Desktop => 1 + DESKTOP_CHILDREN + OUTPUTS * NESTED_CHILDREN,
        _ if program.supervises_domains() => {
            crate::paging::object_layout().tasks() - super::TASK_COUNT
        }
        _ if program.manages_children() => CHILD_CAPACITY,
        _ => 0,
    }
}

/// Whether task slot `slot` can hold a child of `program`. The domain
/// supervisor's children use paged slots.
pub(super) fn is_child_slot(program: Program, slot: usize) -> bool {
    if uses_paged_children(program) {
        (super::TASK_COUNT..crate::paging::object_layout().tasks()).contains(&slot)
    } else {
        (FIRST_CHILD_SLOT..FIRST_CHILD_SLOT + capacity(program)).contains(&slot)
    }
}

/// The slots that hold a child record of the running program.
fn child_slots(runtime: &super::Runtime) -> impl Iterator<Item = usize> + '_ {
    let program = runtime.program;
    runtime
        .tasks
        .slots()
        .filter(move |&slot| is_child_slot(program, slot))
}

/// The child records of task `parent`.
fn children_of(runtime: &super::Runtime, parent: usize) -> impl Iterator<Item = usize> + '_ {
    child_slots(runtime).filter(move |&slot| runtime.tasks.task(slot).parent == Some(parent))
}

/// The child state of slot `slot`, or none for a slot without a record.
fn child_state(runtime: &super::Runtime, slot: usize) -> Option<&State> {
    runtime.tasks.get(slot).map(|task| &task.child)
}

pub(super) struct Children {
    next_id: u64,
    /// Channel grants of the fixed child slots.
    grants: [Option<Grant>; CHILD_CAPACITY],
    waiter: Option<Waiter>,
    stream: Option<OwnedStream>,
    staging: repository::Staging,
    next_stream: u64,
    /// Captured console output of nested parents' children; the bytes are
    /// in `OUTPUT`.
    outputs: [Output; OUTPUTS],
}

/// The occupied part of a byte ring: `length` bytes from `start`, wrapping.
#[derive(Clone, Copy)]
struct Ring {
    start: usize,
    length: usize,
}

impl Ring {
    const EMPTY: Self = Self {
        start: 0,
        length: 0,
    };

    /// Append `data`, which must fit in `bytes`.
    fn push(&mut self, bytes: &mut [u8], data: &[u8]) {
        assert!(bytes.len() - self.length >= data.len());
        for &byte in data {
            bytes[(self.start + self.length) % bytes.len()] = byte;
            self.length += 1;
        }
    }

    /// Copy the oldest bytes to `out` and return how many.
    fn peek(&self, bytes: &[u8], out: &mut [u8]) -> usize {
        let count = self.length.min(out.len());
        for (offset, byte) in out[..count].iter_mut().enumerate() {
            *byte = bytes[(self.start + offset) % bytes.len()];
        }
        count
    }

    /// Drop the `count` oldest bytes of a ring of `capacity` bytes.
    fn consume(&mut self, count: usize, capacity: usize) {
        assert!(count <= self.length);
        self.start = (self.start + count) % capacity;
        self.length -= count;
    }
}

/// One child's standard streams: its captured console output, read by its
/// parent, and its standard input, written by its parent. The bytes are in
/// `STREAMS`.
#[derive(Clone, Copy)]
struct Output {
    child: Option<usize>,
    output: Ring,
    /// Bytes the child wrote, and the writes that waited for room.
    total: u64,
    waits: u64,
    input: Ring,
    /// The parent ended the input.
    input_closed: bool,
    /// Bytes the child read.
    input_total: u64,
}

impl Output {
    const FREE: Self = Self {
        child: None,
        output: Ring::EMPTY,
        total: 0,
        waits: 0,
        input: Ring::EMPTY,
        input_closed: false,
        input_total: 0,
    };
}

/// The bytes of one child's streams.
struct StreamBytes {
    output: [u8; OUTPUT_BYTES],
    input: [u8; INPUT_BYTES],
}

/// The stream bytes, one entry per entry of `Children::outputs`.
struct Streams(core::cell::UnsafeCell<[StreamBytes; OUTPUTS]>);

// SAFETY: Only `with_output` reaches the bytes, under the kernel lock that
// holds the runtime, so one CPU uses them at a time.
unsafe impl Sync for Streams {}

static STREAMS: Streams = Streams(core::cell::UnsafeCell::new(
    [const {
        StreamBytes {
            output: [0; OUTPUT_BYTES],
            input: [0; INPUT_BYTES],
        }
    }; OUTPUTS],
));

/// Run `operation` on the streams `index` and their bytes. The runtime's
/// exclusive borrow shows that the caller holds the kernel lock.
fn with_output<T>(
    runtime: &mut super::Runtime,
    index: usize,
    operation: impl FnOnce(&mut Output, &mut StreamBytes) -> T,
) -> T {
    // SAFETY: The caller holds the kernel lock, as the runtime's exclusive
    // borrow shows, and no other reference to the bytes outlives a call.
    let bytes = unsafe { &mut (*STREAMS.0.get())[index] };
    operation(&mut runtime.children.outputs[index], bytes)
}

/// The output ring of child `slot`, if its console output is captured.
fn output_of(runtime: &super::Runtime, slot: usize) -> Option<usize> {
    runtime
        .children
        .outputs
        .iter()
        .position(|output| output.child == Some(slot))
}

/// Add console output `bytes` of task `slot` to its parent's buffer.
/// Return None if its output is not captured, or whether the buffer had
/// room for the whole piece; if not, nothing was added and the write waits.
/// Whether the task in `slot` writes its console output to its parent.
pub(super) fn captures_output(slot: usize) -> bool {
    with_runtime_mut(|runtime| output_of(runtime, slot).is_some())
}

pub(super) fn capture_output(slot: usize, bytes: &[u8]) -> Option<bool> {
    with_runtime_mut(|runtime| {
        let index = output_of(runtime, slot)?;
        Some(with_output(runtime, index, |output, streams| {
            if OUTPUT_BYTES - output.output.length < bytes.len() {
                output.waits += 1;
                return false;
            }
            output.total += bytes.len() as u64;
            output.output.push(&mut streams.output, bytes);
            true
        }))
    })
}

/// Copy the captured output of the caller's child `id` to the caller's
/// memory, oldest first, and drop what was copied.
// Keeps its buffer out of the caller's stack frame.
#[inline(never)]
fn read_output(
    caller: usize,
    caller_root: u64,
    id: u64,
    address: u64,
    capacity: u64,
) -> Result<u64, u64> {
    let capacity = usize::try_from(capacity)
        .unwrap_or(usize::MAX)
        .min(OUTPUT_BYTES);
    let mut bytes = [0; OUTPUT_BYTES];
    let count = with_runtime_mut(|runtime| -> Result<usize, u64> {
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        let Some(index) = output_of(runtime, slot) else {
            return Ok(0);
        };
        Ok(with_output(runtime, index, |output, streams| {
            output.output.peek(&streams.output, &mut bytes[..capacity])
        }))
    })?;
    if count == 0 {
        return Ok(0);
    }
    let range = UserRange::new(address, count).ok_or(TASK_BAD_ARGUMENT)?;
    with_user_memory(caller, caller_root, |memory| {
        memory.write(range, &bytes[..count])
    })?;
    // Only the caller drains its child's ring, so these bytes are still
    // its oldest.
    with_runtime_mut(|runtime| {
        if let Some(index) = slot_of(runtime, caller, id).and_then(|slot| output_of(runtime, slot))
        {
            with_output(runtime, index, |output, _| {
                output.output.consume(count, OUTPUT_BYTES);
            });
        }
    });
    Ok(count as u64)
}

/// Whether child `slot` has captured output its parent has not read.
fn output_pending(runtime: &super::Runtime, slot: usize) -> bool {
    output_of(runtime, slot).is_some_and(|index| runtime.children.outputs[index].output.length != 0)
}

/// Copy up to `length` bytes from the caller's memory to the standard input
/// of its child `id`, and return how many fit.
// Keeps its buffer out of the caller's stack frame.
#[inline(never)]
fn write_input(
    caller: usize,
    caller_root: u64,
    id: u64,
    length: u64,
    address: u64,
) -> Result<u64, u64> {
    let length = usize::try_from(length)
        .unwrap_or(usize::MAX)
        .min(INPUT_BYTES);
    let room = with_runtime(|runtime| {
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        let index = output_of(runtime, slot).ok_or(TASK_NOT_FOUND)?;
        let streams = &runtime.children.outputs[index];
        if streams.input_closed {
            return Err(TASK_INVALID_OPERATION);
        }
        Ok(INPUT_BYTES - streams.input.length)
    })?;
    let count = length.min(room);
    if count == 0 {
        return Ok(0);
    }
    let mut bytes = [0; INPUT_BYTES];
    let range = UserRange::new(address, count).ok_or(TASK_BAD_ARGUMENT)?;
    with_user_memory(caller, caller_root, |memory| {
        memory.read(range, &mut bytes[..count])
    })?;
    // Only the caller fills its child's input, so the room is still there.
    with_runtime_mut(|runtime| {
        let index = slot_of(runtime, caller, id)
            .and_then(|slot| output_of(runtime, slot))
            .expect("the child keeps its streams until collected");
        with_output(runtime, index, |output, streams| {
            output.input.push(&mut streams.input, &bytes[..count]);
        });
    });
    Ok(count as u64)
}

/// End the standard input of the caller's child `id`.
fn close_input(caller: usize, id: u64) -> Result<u64, u64> {
    with_runtime_mut(|runtime| {
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        let index = output_of(runtime, slot).ok_or(TASK_NOT_FOUND)?;
        runtime.children.outputs[index].input_closed = true;
        Ok(0)
    })
}

/// Move up to `capacity` bytes of task `index`'s standard input to its
/// memory at `address`. Return `RETRY` while the input is empty and open,
/// and zero at its end.
// Keeps its buffer out of the caller's stack frame.
#[inline(never)]
pub(super) fn read_input(
    index: usize,
    caller_root: u64,
    address: u64,
    capacity: u64,
) -> Result<u64, u64> {
    let capacity = usize::try_from(capacity)
        .unwrap_or(usize::MAX)
        .min(INPUT_BYTES);
    if capacity == 0 {
        return Err(TASK_BAD_ARGUMENT);
    }
    let mut bytes = [0; INPUT_BYTES];
    let count = with_runtime_mut(|runtime| {
        let streams = output_of(runtime, index).ok_or(TASK_DENIED)?;
        with_output(runtime, streams, |output, streams| {
            match output.input.peek(&streams.input, &mut bytes[..capacity]) {
                0 if output.input_closed => Ok(0),
                0 => Err(RETRY),
                count => Ok(count),
            }
        })
    })?;
    if count == 0 {
        return Ok(0);
    }
    let range = UserRange::new(address, count).ok_or(TASK_BAD_ARGUMENT)?;
    with_user_memory(index, caller_root, |memory| {
        memory.write(range, &bytes[..count])
    })?;
    // Only this task drains its input, so these bytes are still its oldest.
    with_runtime_mut(|runtime| {
        let streams = output_of(runtime, index).expect("a live task keeps its streams");
        with_output(runtime, streams, |output, _| {
            output.input.consume(count, INPUT_BYTES);
            output.input_total += count as u64;
        });
    });
    Ok(count as u64)
}

struct OwnedStream {
    slot: usize,
    handle: u64,
    data: crate::console::TcpStream,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Each pending child keeps its initial context in its record"
)]
pub(super) enum State {
    Empty,
    Pending { id: u64, context: x86::UserContext },
    Running { id: u64 },
    Finished { id: u64, completion: Completion },
}

/// The grant a spawn asks for its child (docs/adr/kernel-task-authority.md).
pub(super) use nova_abi::authority::Grant as Access;

/// The startup mode of a built-in desktop client with grant `access`.
fn desktop_startup(access: Access) -> Option<&'static str> {
    match access {
        Access::DesktopTerminal => Some(nova_abi::user::DESKTOP_TERMINAL_MODE),
        Access::DesktopFiles => Some(nova_abi::user::DESKTOP_FILES_MODE),
        _ => None,
    }
}

impl State {
    pub(super) fn id(&self) -> Option<u64> {
        match self {
            Self::Empty => None,
            Self::Pending { id, .. } | Self::Running { id, .. } | Self::Finished { id, .. } => {
                Some(*id)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Completion {
    pub(super) outcome: u64,
    pub(super) detail: u64,
}

impl Completion {
    fn reply(self, context: &mut x86::UserContext, detailed: bool) {
        set_reply(context, TASK_OK, self.outcome);
        if detailed {
            context.set_auxiliary_value(self.detail);
        }
    }
}

struct Waiter {
    /// The task slot of the child the parent waits for.
    slot: usize,
    detailed: bool,
    context: x86::UserContext,
}

impl Children {
    pub(super) const fn new() -> Self {
        Self {
            next_id: 2,
            grants: [const { None }; CHILD_CAPACITY],
            waiter: None,
            stream: None,
            staging: repository::Staging::new(),
            next_stream: 1,
            outputs: [Output::FREE; OUTPUTS],
        }
    }
}

/// Serve a task-control call of task `caller`, which holds the
/// `CHILDREN` authority. A program's first task makes every call its role
/// allows; a child that is itself a parent, the desktop's Terminal, only
/// runs, reads, cancels and collects its own programs
/// (docs/adr/kernel-session-parents.md).
pub(super) fn control(
    context: &mut x86::UserContext,
    caller_root: u64,
    caller: usize,
    role: Authority,
) {
    // SAFETY: The sole CPU is in a user interrupt gate with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    let (selection, argument) = context.arguments();
    let operation = context.operation();
    let nested_call = matches!(
        operation,
        TASK_SPAWN_ARGS
            | TASK_SPAWN_PACKAGE
            | TASK_WAIT
            | TASK_WAIT_DETAIL
            | TASK_FILE_NAME
            | TASK_READ_OUTPUT
            | TASK_WRITE_INPUT
            | TASK_CLOSE_INPUT
            | TASK_CANCEL
    );
    if !nested_call && !role.contains(Authority::LEADER) {
        set_reply(context, TASK_DENIED, 0);
        return;
    }
    let reply = match operation {
        TASK_SPAWN => spawn(
            &mut serial,
            caller,
            caller_root,
            selection,
            SpawnPayload::Legacy(argument),
        ),
        TASK_SPAWN_ARGS
        | TASK_SPAWN_FILE_WRITER
        | TASK_SPAWN_UDP
        | TASK_SPAWN_TCP
        | TASK_SPAWN_REPOSITORY
        | TASK_SPAWN_DISPLAY => spawn(
            &mut serial,
            caller,
            caller_root,
            selection,
            SpawnPayload::Arguments {
                address: argument,
                length: context.value(),
                access: match operation {
                    TASK_SPAWN_FILE_WRITER => Access::FileWriter,
                    TASK_SPAWN_UDP => Access::Udp,
                    TASK_SPAWN_TCP => Access::Tcp,
                    TASK_SPAWN_REPOSITORY => Access::Repository,
                    TASK_SPAWN_DISPLAY => Access::Display,
                    _ => Access::Ordinary,
                },
            },
        ),
        nova_abi::user::TASK_SPAWN_DESKTOP_SESSION => spawn(
            &mut serial,
            caller,
            caller_root,
            0,
            SpawnPayload::Arguments {
                address: 0,
                length: 0,
                access: Access::DesktopSession,
            },
        ),
        nova_abi::user::TASK_DESKTOP_SPAWN_TERMINAL | nova_abi::user::TASK_DESKTOP_SPAWN_FILES => {
            spawn(
                &mut serial,
                caller,
                caller_root,
                0,
                SpawnPayload::Arguments {
                    address: 0,
                    length: 0,
                    access: if operation == nova_abi::user::TASK_DESKTOP_SPAWN_FILES {
                        Access::DesktopFiles
                    } else {
                        Access::DesktopTerminal
                    },
                },
            )
        }
        TASK_SPAWN_DISK | TASK_SPAWN_PACKAGE => spawn(
            &mut serial,
            caller,
            caller_root,
            0,
            SpawnPayload::Disk {
                address: selection,
                name_length: argument,
                argument_length: context.value(),
                installed: operation == TASK_SPAWN_PACKAGE,
            },
        ),
        TASK_PACKAGE => package_control(caller, caller_root, selection, argument, context.value()),
        TASK_GRANT_IPC => grant_ipc(&mut serial, selection),
        TASK_BUFFER_CREATE | TASK_BUFFER_GRANT | TASK_BUFFER_REVOKE | TASK_BUFFER_DESTROY => {
            super::buffers::control(&mut serial, caller, caller_root, operation, context)
        }
        nova_abi::user::TASK_DESKTOP_CLOSE_CLIENT => {
            close_desktop_client(&mut serial, caller, caller_root, selection)
        }
        TASK_READ_CONSOLE => read_console(&mut serial, caller),
        TASK_FILE_NAME => file_name(caller, selection, argument),
        TASK_STORAGE => storage(caller, selection, argument),
        TASK_READ_OUTPUT => read_output(caller, caller_root, selection, context.value(), argument),
        TASK_WRITE_INPUT => write_input(caller, caller_root, selection, argument, context.value()),
        TASK_CLOSE_INPUT => close_input(caller, selection),
        TASK_CANCEL => cancel_child(&mut serial, caller, caller_root, selection),
        TASK_WAIT | TASK_WAIT_DETAIL => match wait(&mut serial, caller, context, selection) {
            Ok(Wait::Ready(completion)) => {
                completion.reply(context, context.operation() == TASK_WAIT_DETAIL);
                return;
            }
            Ok(Wait::Blocked(decision)) => {
                *context = super::next_for_bsp(decision)
                    .expect("a live child runs or its wait is answered");
                return;
            }
            Err(status) => Err(status),
        },
        _ => Err(TASK_INVALID_OPERATION),
    };
    match reply {
        Ok(value) => set_reply(context, TASK_OK, value),
        Err(status) => set_reply(context, status, 0),
    }
}

fn close_desktop_client(
    serial: &mut Serial,
    caller: usize,
    caller_root: u64,
    id: u64,
) -> Result<u64, u64> {
    let (slot, live) = with_runtime(|runtime| {
        if !runtime.authority(caller).contains(Authority::DESKTOP) {
            return Err(TASK_DENIED);
        }
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        let live = matches!(
            runtime.tasks.task(slot).child,
            State::Pending { .. } | State::Running { .. }
        );
        Ok((slot, live))
    })?;
    if live {
        cancel(serial, slot);
        switch_tracked_root(caller_root);
    }
    with_runtime_mut(|runtime| runtime.tasks.task_mut(slot).child = State::Empty);
    collect_slot(slot);
    writeln!(serial, "Desktop client collected: id={id}").unwrap();
    Ok(0)
}

fn set_reply(context: &mut x86::UserContext, status: u64, value: u64) {
    context.set_status(status);
    context.set_value(value);
}

fn read_console(serial: &mut Serial, caller: usize) -> Result<u64, u64> {
    let allowed = with_runtime(|runtime| {
        let authority = runtime.authority(caller);
        (authority.contains(Authority::SHELL)
            || authority.contains(Authority::MANAGER.union(Authority::LEADER)))
            && alone(runtime, caller)
    });
    if !allowed {
        return Err(TASK_DENIED);
    }
    // There is no other live task to schedule while the leader waits for input.
    loop {
        if let Some(input) = crate::console::poll_byte(serial) {
            return input.map(u64::from).map_err(|_| TASK_CONSOLE_ERROR);
        }
        let before = crate::cputime::now();
        // SAFETY: The BSP task gate masks interrupts. No runtime or device
        // lock is held. The PIT and wake gates return to this ring-zero
        // frame. The 100 Hz PIT bounds the wait for polling-only input.
        unsafe { x86::wait_for_interrupt() };
        let slept = crate::cputime::now().saturating_sub(before);
        with_runtime_mut(|runtime| {
            let task = runtime.task(caller);
            task.exclude_halt(super::BOOTSTRAP_CPU_SLOT, slept);
            task.charge_running(super::BOOTSTRAP_CPU_SLOT);
            runtime.roll_cpu_period();
        });
    }
}

fn storage(caller: usize, operation: u64, argument: u64) -> Result<u64, u64> {
    with_runtime_mut(|runtime| {
        if !runtime.authority(caller).contains(Authority::SHELL) || !alone(runtime, caller) {
            return Err(TASK_DENIED);
        }
        // SAFETY: The shell's gate runs on the BSP with interrupts masked.
        // The active shell is alone, and no other path owns the controller.
        unsafe { runtime.storage.call(operation, argument) }
    })
}

pub(super) fn transfer_file(
    index: usize,
    caller_root: u64,
    operation: u64,
    packet: u64,
    name_length: u64,
    capacity: u64,
    file_offset: u64,
) -> Result<u64, u64> {
    let mutating = !matches!(operation, TASK_READ_FILE | TASK_READ_FILE_AT);
    check_file_access(index, mutating)?;
    if !(1..=MAX_NAME as u64).contains(&name_length) {
        return Err(TASK_INVALID_FILE_NAME);
    }
    match operation {
        TASK_REMOVE_FILE if capacity != 0 => return Err(TASK_BAD_ARGUMENT),
        TASK_RENAME_FILE if !(1..=MAX_NAME as u64).contains(&capacity) => {
            return Err(TASK_INVALID_FILE_NAME);
        }
        TASK_READ_FILE_AT if capacity > MAX_FILE_READ_CHUNK as u64 => {
            return Err(TASK_BAD_ARGUMENT);
        }
        TASK_WRITE_FILE_AT if capacity > MAX_FILE_WRITE_CHUNK as u64 => {
            return Err(TASK_FILE_TOO_LONG);
        }
        _ if capacity > MAX_FILE_TEXT as u64 => return Err(TASK_BAD_ARGUMENT),
        _ => {}
    }
    let name_length = name_length as usize;
    let capacity = capacity as usize;
    let range = UserRange::new(packet, name_length + capacity).ok_or(TASK_BAD_ARGUMENT)?;
    let (name_range, data_range) = (
        range.prefix(name_length).expect("name within packet"),
        range.skip(name_length).expect("data within packet"),
    );

    with_user_memory(index, caller_root, |memory| {
        let mut name = [0; MAX_NAME];
        let name = &mut name[..name_length];
        memory.read(name_range, name)?;
        let name = validated_file_name(name)?;
        if mutating {
            let mut buffer = [0; MAX_FILE_TEXT];
            let data = &mut buffer[..capacity];
            memory.read(data_range, data)?;
            let replacement = if operation == TASK_RENAME_FILE {
                Some(validated_file_name(data)?)
            } else {
                None
            };
            // SAFETY: This is the only CPU, the shell is suspended, and IF is clear.
            unsafe {
                crate::storage::update_saved_directory(|directory| match operation {
                    TASK_WRITE_FILE => directory.write(name, data),
                    TASK_WRITE_FILE_AT => directory.write_at(name, file_offset, data),
                    TASK_REMOVE_FILE => directory.remove(name),
                    TASK_RENAME_FILE => {
                        directory.rename(name, replacement.expect("validated rename"))
                    }
                    _ => unreachable!(),
                })?
            };
            return Ok(0);
        }
        // SAFETY: This is the only CPU, the shell is suspended, and IF is clear.
        let directory = unsafe { crate::storage::read_directory()? };
        let file = directory.find(name).ok_or(TASK_FILE_MISSING)?;
        let text = if operation == TASK_READ_FILE_AT {
            file.read_at(file_offset, capacity)
        } else {
            let text = file.text();
            if text.len() > capacity {
                return Err(TASK_BUFFER_TOO_SMALL);
            }
            text
        };
        memory.write(data_range.prefix(text.len()).expect("text fits"), text)?;
        Ok(text.len() as u64)
    })
}

fn validated_file_name(bytes: &[u8]) -> Result<&str, u64> {
    core::str::from_utf8(bytes)
        .ok()
        .filter(|name| valid_name(name))
        .ok_or(TASK_INVALID_FILE_NAME)
}

pub(super) fn list_files(
    index: usize,
    caller_root: u64,
    packet: u64,
    capacity: u64,
) -> Result<u64, u64> {
    check_file_access(index, false)?;
    if capacity > MAX_LIST_BYTES as u64 {
        return Err(TASK_BAD_ARGUMENT);
    }
    let capacity = capacity as usize;
    let range = UserRange::new(packet, capacity).ok_or(TASK_BAD_ARGUMENT)?;
    with_user_memory(index, caller_root, |memory| {
        // SAFETY: This is the only CPU, the shell is suspended, and IF is clear.
        let directory = unsafe { crate::storage::read_directory()? };
        let listing = Listing::from_directory(&directory);
        let bytes = listing.as_bytes();
        if bytes.len() > capacity {
            return Err(TASK_BUFFER_TOO_SMALL);
        }
        memory.write(range.prefix(bytes.len()).expect("listing fits"), bytes)?;
        Ok(bytes.len() as u64)
    })
}

/// Whether the shell runs without children, as console input, storage and
/// package management require.
/// Whether `caller` is the only live task: the shell's console input,
/// storage and package changes need the machine to themselves.
fn alone(runtime: &super::Runtime, caller: usize) -> bool {
    runtime.tasks.live().all(|slot| slot == caller)
}

/// Require that task `index` holds `needed`.
fn require(index: usize, needed: Authority) -> Result<(), u64> {
    with_runtime(|runtime| runtime.authority(index).contains(needed))
        .then_some(())
        .ok_or(TASK_DENIED)
}

/// Allow a shell child to read saved files, and one spawned as a file
/// writer to change them.
pub(super) fn check_file_access(index: usize, writing: bool) -> Result<(), u64> {
    require(
        index,
        if writing {
            Authority::FILE_WRITE
        } else {
            Authority::FILE_READ
        },
    )
}

/// Allow the desktop server, or a shell child spawned with the display grant.
pub(super) fn check_display_access(index: usize) -> Result<(), u64> {
    require(index, Authority::DISPLAY)
}

/// Allow a shell child spawned with the grant `access` needs. A repository
/// grant includes TCP.
fn check_network_access(index: usize, access: Access) -> Result<(), u64> {
    let needed = match access {
        Access::Udp => Authority::UDP,
        Access::Tcp => Authority::TCP,
        Access::Repository => Authority::REPOSITORY,
        _ => return Err(TASK_DENIED),
    };
    require(index, needed)
}

pub(super) fn network_exchange(
    operation: u64,
    index: usize,
    caller_root: u64,
    packet: u64,
    length: u64,
    capacity: u64,
) -> Result<u64, u64> {
    let (access, limit) = if operation == TASK_TCP_EXCHANGE {
        (Access::Tcp, TCP_MAX_PAYLOAD)
    } else {
        (Access::Udp, UDP_MAX_PAYLOAD)
    };
    check_network_access(index, access)?;
    if with_runtime(|runtime| runtime.children.stream.is_some()) {
        return Err(TASK_BUSY);
    }
    let extent = length.max(capacity);
    if extent > limit as u64 {
        return Err(TASK_BAD_ARGUMENT);
    }
    let range = UserRange::new(packet, extent as usize).ok_or(TASK_BAD_ARGUMENT)?;
    let mut input = [0; TCP_MAX_PAYLOAD];
    let input = &mut input[..length as usize];
    // The reply overwrites the request, so check that before the exchange.
    with_user_memory(index, caller_root, |memory| {
        memory.check(
            range.prefix(capacity as usize).expect("within extent"),
            true,
        )?;
        memory.read(range.prefix(input.len()).expect("within extent"), input)
    })?;
    let mut output = [0; TCP_MAX_PAYLOAD];
    let destination = &mut output[..capacity as usize];
    let count = match access {
        Access::Tcp => crate::console::tcp_exchange(input, destination),
        Access::Udp => crate::console::udp_exchange(input, destination),
        _ => unreachable!(),
    }?;
    with_user_memory(index, caller_root, |memory| {
        memory.write(
            range.prefix(count).expect("reply fits capacity"),
            &output[..count],
        )?;
        Ok(count as u64)
    })
}

pub(super) fn tcp_stream(
    operation: u64,
    index: usize,
    caller_root: u64,
    packet: u64,
    length: u64,
    handle: u64,
) -> Result<u64, u64> {
    check_network_access(index, Access::Tcp)?;
    if operation == TASK_TCP_OPEN {
        let handle = with_runtime(|runtime| {
            let children = &runtime.children;
            if children.stream.is_some() || children.next_stream == u64::MAX {
                return Err(TASK_BUSY);
            }
            Ok(children.next_stream)
        })?;
        let data = crate::console::open_tcp_stream()?;
        with_runtime_mut(|runtime| {
            let children = &mut runtime.children;
            children.stream = Some(OwnedStream {
                slot: index,
                handle,
                data,
            });
            children.next_stream += 1;
        });
        return Ok(handle);
    }
    if operation == TASK_TCP_CLOSE {
        let stream =
            with_runtime_mut(|runtime| take_stream(&mut runtime.children, index, Some(handle)))
                .ok_or(TASK_TCP_CLOSED)?;
        stream.close()?;
        return Ok(0);
    }

    let transfer = matches!(operation, TASK_TCP_READ | TASK_TCP_WRITE);
    let length = usize::try_from(length).map_err(|_| TASK_BAD_ARGUMENT)?;
    let range = if transfer {
        if !(1..=TCP_MAX_PAYLOAD).contains(&length) {
            return Err(TASK_BAD_ARGUMENT);
        }
        UserRange::new(packet, length).ok_or(TASK_BAD_ARGUMENT)?
    } else {
        UserRange::new(0, 0).expect("empty range")
    };
    let mut bytes = [0; TCP_MAX_PAYLOAD];
    match operation {
        TASK_TCP_WRITE => with_user_memory(index, caller_root, |memory| {
            memory.read(range, &mut bytes[..length])
        })?,
        // A read consumes stream data, so the destination is checked first.
        TASK_TCP_READ => {
            with_user_memory(index, caller_root, |memory| memory.check(range, true))?;
        }
        _ => {}
    }
    let result = with_runtime_mut(|runtime| {
        let stream = &mut runtime
            .children
            .stream
            .as_mut()
            .filter(|stream| stream.slot == index && stream.handle == handle)
            .ok_or(TASK_TCP_CLOSED)?
            .data;
        match operation {
            TASK_TCP_WRITE => stream.write(&bytes[..length]),
            TASK_TCP_READ => stream.read(&mut bytes[..length]),
            TASK_TCP_FINISH => stream.finish().map(|()| 0),
            _ => Err(TASK_INVALID_OPERATION),
        }
    });
    if let Err(status) = result
        && status != TASK_TCP_CLOSED
        && !(status == TASK_NETWORK_TIMEOUT && operation == TASK_TCP_READ)
        && let Some(stream) =
            with_runtime_mut(|runtime| take_stream(&mut runtime.children, index, Some(handle)))
    {
        let _ = stream.close();
    }
    let count = result?;
    if operation == TASK_TCP_READ {
        with_user_memory(index, caller_root, |memory| {
            memory.write(range.prefix(count).expect("read fits"), &bytes[..count])
        })?;
    }
    Ok(count as u64)
}

pub(super) fn stage_package(
    index: usize,
    caller_root: u64,
    address: u64,
    size: u64,
    operation: u64,
) -> Result<u64, u64> {
    check_network_access(index, Access::Repository)?;
    repository::control(index, caller_root, address, size, operation)
}

fn take_stream(
    children: &mut Children,
    slot: usize,
    handle: Option<u64>,
) -> Option<crate::console::TcpStream> {
    children
        .stream
        .take_if(|stream| stream.slot == slot && handle.is_none_or(|id| stream.handle == id))
        .map(|stream| stream.data)
}

/// Copy `bytes.len()` bytes from the caller's memory at `address`.
pub(super) fn read_user(
    index: usize,
    caller_root: u64,
    address: u64,
    bytes: &mut [u8],
) -> Result<(), u64> {
    let range = UserRange::new(address, bytes.len()).ok_or(TASK_BAD_ARGUMENT)?;
    with_user_memory(index, caller_root, |memory| memory.read(range, bytes))
}

/// The memory of a task suspended in a system call, reached by walking its
/// own page tables (docs/adr/kernel-user-buffers.md).
pub(super) struct UserMemory<'a> {
    task: &'a crate::paging::TaskAddressSpace,
    window: &'a mut crate::paging::FrameWindow,
}

impl<'a> UserMemory<'a> {
    pub(super) fn new(
        task: &'a crate::paging::TaskAddressSpace,
        window: &'a mut crate::paging::FrameWindow,
    ) -> Self {
        Self { task, window }
    }

    pub(super) fn read(&mut self, range: UserRange, bytes: &mut [u8]) -> Result<(), u64> {
        self.task.read_user(self.window, range, bytes)
    }

    pub(super) fn write(&mut self, range: UserRange, bytes: &[u8]) -> Result<(), u64> {
        self.task.write_user(self.window, range, bytes)
    }

    /// Check a range before a call changes state that a later refusal to
    /// copy its result could not undo.
    pub(super) fn check(&mut self, range: UserRange, write: bool) -> Result<(), u64> {
        self.task.check_user(self.window, range, write)
    }
}

/// Run `operation` on the memory of task `index`, the suspended caller,
/// under the bootstrap root, and return to `caller_root` afterwards.
pub(super) fn with_user_memory<T>(
    index: usize,
    caller_root: u64,
    operation: impl FnOnce(&mut UserMemory<'_>) -> Result<T, u64>,
) -> Result<T, u64> {
    with_bootstrap(caller_root, |runtime| {
        let task = runtime
            .tasks
            .space_mut(index)
            .expect("system call caller must be live");
        operation(&mut UserMemory::new(task, &mut runtime.programs.window))
    })
}

fn package_control(
    caller: usize,
    caller_root: u64,
    operation: u64,
    address: u64,
    size: u64,
) -> Result<u64, u64> {
    let allowed = with_runtime(|runtime| {
        let authority = runtime.authority(caller);
        (authority.contains(Authority::SHELL) && alone(runtime, caller))
            || (authority.contains(Authority::DESKTOP)
                && operation == PACKAGE_LIST
                && runtime.display_owner == Some(caller))
    });
    if !allowed {
        return Err(TASK_DENIED);
    }
    let size = usize::try_from(size).map_err(|_| TASK_BAD_ARGUMENT)?;
    let range = UserRange::new(address, size).ok_or(TASK_BAD_ARGUMENT)?;
    with_bootstrap(caller_root, |runtime| {
        let window = &mut runtime.programs.window;
        let parent = runtime
            .tasks
            .space_mut(caller)
            .expect("package caller must be live");
        match operation {
            PACKAGE_LIST if matches!(size, PACKAGE_LIST_BYTES | LEGACY_PACKAGE_LIST_BYTES) => {
                let mut listing = [0; PACKAGE_LIST_BYTES];
                // SAFETY: This BSP gate masks interrupts and owns the storage controller.
                let length = unsafe { crate::storage::list_packages(&mut listing[..size])? };
                parent.write_user(
                    window,
                    range.prefix(length + 1).expect("listing fits"),
                    &listing[..=length],
                )?;
                Ok(length as u64)
            }
            PACKAGE_INSTALL | PACKAGE_REMOVE | PACKAGE_UPDATE if (1..=MAX_NAME).contains(&size) => {
                let mut bytes = [0; MAX_NAME];
                let name = &mut bytes[..size];
                parent.read_user(window, range, name)?;
                let name = validated_file_name(name)?;
                let source_open = |id| runtime.tasks.keeps_data_node(id);
                // SAFETY: The shell is alone on the BSP and the gate masks interrupts.
                unsafe {
                    if operation == PACKAGE_REMOVE {
                        crate::storage::remove_package(name, &source_open)?;
                    } else {
                        crate::storage::register_package(
                            name,
                            operation == PACKAGE_UPDATE,
                            &source_open,
                        )?;
                    }
                }
                Ok(0)
            }
            _ => Err(TASK_BAD_ARGUMENT),
        }
    })
}

fn file_name(caller: usize, index: u64, offset: u64) -> Result<u64, u64> {
    with_runtime(|runtime| {
        // The desktop server looks up its window applications by name, and
        // its Terminal the programs it runs.
        if !runtime.authority(caller).contains(Authority::CATALOG) {
            return Err(TASK_DENIED);
        }
        let index = usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?;
        let name = runtime
            .programs
            .ramfs
            .and_then(|ramfs| ramfs.executable_name(index))
            .ok_or(TASK_NOT_FOUND)?;
        let byte = usize::try_from(offset)
            .ok()
            .and_then(|i| name.as_bytes().get(i));
        Ok(u64::from(byte.copied().unwrap_or(0)))
    })
}

#[derive(Clone, Copy)]
enum SpawnPayload {
    Legacy(u64),
    Arguments {
        address: u64,
        length: u64,
        access: Access,
    },
    Disk {
        address: u64,
        name_length: u64,
        argument_length: u64,
        installed: bool,
    },
}

impl SpawnPayload {
    /// The grant the spawn asks for its child.
    fn access(&self) -> Access {
        match *self {
            Self::Arguments { access, .. } => access,
            Self::Legacy(_) | Self::Disk { .. } => Access::Ordinary,
        }
    }
}

fn spawn(
    serial: &mut Serial,
    caller: usize,
    caller_root: u64,
    executable: u64,
    payload: SpawnPayload,
) -> Result<u64, u64> {
    let (id, slot, mode, file, authority, output) = with_runtime(|runtime| {
        // A parent that does not lead its session runs programs whose
        // console output it reads (docs/adr/kernel-session-parents.md).
        let role = role(runtime, caller);
        let nested = role == Role::Terminal;
        let arguments = matches!(
            payload,
            SpawnPayload::Arguments {
                access: Access::Ordinary,
                ..
            }
        );
        let desktop_mode = matches!(payload, SpawnPayload::Arguments { access, .. } if desktop_startup(access).is_some());
        let desktop_package = matches!(
            payload,
            SpawnPayload::Disk {
                installed: true,
                argument_length: 0,
                ..
            }
        ) && runtime.display_owner == Some(caller);
        let allowed = match role {
            // The Terminal runs catalog programs and installed packages.
            Role::Terminal => {
                arguments
                    || matches!(
                        payload,
                        SpawnPayload::Disk {
                            installed: true,
                            ..
                        }
                    )
            }
            Role::Shell => !desktop_mode,
            Role::Desktop => arguments || desktop_package || (desktop_mode && executable == 0),
            // The domain supervisor starts tenants from its own image.
            Role::Supervisor => arguments,
            // The resource manager starts installed packages, and only in
            // a tenant's domain through TASK_DOMAIN_SPAWN_PACKAGE (ADR 0131).
            Role::Manager => {
                matches!(
                    payload,
                    SpawnPayload::Disk {
                        installed: true,
                        ..
                    }
                ) && runtime.domains.target.is_some()
            }
            Role::Session => matches!(
                payload,
                SpawnPayload::Arguments {
                    access: Access::DesktopSession,
                    ..
                }
            ),
            Role::Probe(_) => matches!(payload, SpawnPayload::Legacy(_)),
        };
        if !allowed {
            return Err(TASK_DENIED);
        }
        // The parent grants only what its own authority lets it delegate.
        let authority = runtime
            .authority(caller)
            .child(payload.access())
            .ok_or(TASK_DENIED)?;
        let (limit, mode, file) = match (role, executable) {
            (Role::Terminal, _) if matches!(payload, SpawnPayload::Disk { .. }) => {
                (NESTED_CHILDREN, None, None)
            }
            // Neither the shell, catalog entry 0, nor the desktop image.
            (Role::Terminal, index) => {
                let fs = runtime
                    .programs
                    .ramfs
                    .expect("desktop has a RAM filesystem");
                let index = usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?;
                if index == 0
                    || fs.desktop_index() == Some(index)
                    || fs.session_index() == Some(index)
                {
                    return Err(TASK_DENIED);
                }
                let template = fs.executable(index)?;
                let name = fs
                    .executable_name(index)
                    .expect("validated catalog executable");
                (NESTED_CHILDREN, None, Some((template, name)))
            }
            (Role::Probe(Program::Launcher), EXECUTABLE_HELLO)
                if runtime.programs.hello.is_some() =>
            {
                (1, None, None)
            }
            (Role::Probe(Program::Init), EXECUTABLE_HEALTH) => {
                (CHILD_CAPACITY, Some(HEALTH_SERVICE_MODE), None)
            }
            (Role::Probe(Program::Init), EXECUTABLE_WORKER) => {
                (CHILD_CAPACITY, Some(WORKER_SERVICE_MODE), None)
            }
            (Role::Probe(Program::Buffers), EXECUTABLE_HEALTH) => {
                (CHILD_CAPACITY, Some(HEALTH_SERVICE_MODE), None)
            }
            (Role::Probe(Program::Buffers), EXECUTABLE_WORKER) => {
                (CHILD_CAPACITY, Some(BUFFER_WORKER_MODE), None)
            }
            (Role::Shell, _) if matches!(payload, SpawnPayload::Disk { .. }) => (1, None, None),
            (Role::Manager, _) => (CHILD_CAPACITY, None, None),
            (Role::Desktop, _) if desktop_package => (DESKTOP_CHILDREN, None, None),
            // The session's one desktop server.
            (Role::Session, _) => {
                let fs = runtime
                    .programs
                    .ramfs
                    .expect("desktop has a RAM filesystem");
                let index = fs.desktop_index().ok_or(TASK_NOT_FOUND)?;
                let template = fs.executable(index)?;
                let name = fs
                    .executable_name(index)
                    .expect("validated catalog executable");
                (1, None, Some((template, name)))
            }
            // Selection 0 is the server's own image; any other selection is
            // a catalog index, so the server can start window applications
            // but never the shell, which is catalog entry 0.
            (Role::Desktop, selection) => {
                let fs = runtime
                    .programs
                    .ramfs
                    .expect("desktop has a RAM filesystem");
                let index = match selection {
                    0 => fs.desktop_index().ok_or(TASK_NOT_FOUND)?,
                    index => usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?,
                };
                if fs.session_index() == Some(index) {
                    return Err(TASK_DENIED);
                }
                let template = fs.executable(index)?;
                let name = fs
                    .executable_name(index)
                    .expect("validated catalog executable");
                (DESKTOP_CHILDREN, None, Some((template, name)))
            }
            (Role::Supervisor, 0) => {
                // The domain supervisor's children use paged slots.
                let fs = runtime
                    .programs
                    .ramfs
                    .expect("domains has a RAM filesystem");
                let index = fs.domains_index().ok_or(TASK_NOT_FOUND)?;
                let template = fs.executable(index)?;
                let name = fs
                    .executable_name(index)
                    .expect("validated catalog executable");
                (CHILD_CAPACITY, None, Some((template, name)))
            }
            (Role::Shell, index) => {
                let index = usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?;
                let fs = runtime.programs.ramfs.expect("shell has a RAM filesystem");
                let template = fs.executable(index)?;
                let name = fs
                    .executable_name(index)
                    .expect("validated catalog executable");
                (1, None, Some((template, name)))
            }
            _ => return Err(TASK_NOT_FOUND),
        };
        let id = runtime.children.next_id;
        if id == u64::MAX {
            return Err(TASK_BUSY);
        }
        let slot = if uses_paged_children(runtime.program) {
            // The desktop's clients count against its window limit, and a
            // Terminal's program against its own, until the parent collects
            // them; domain quotas bound the supervisor's.
            if !matches!(role, Role::Supervisor | Role::Manager)
                && children_of(runtime, caller).count() >= limit
            {
                return Err(TASK_BUSY);
            }
            runtime.tasks.free_paged().ok_or(TASK_BUSY)?
        } else {
            (FIRST_CHILD_SLOT..FIRST_CHILD_SLOT + limit)
                .find(|&slot| matches!(child_state(runtime, slot), Some(State::Empty)))
                .ok_or(TASK_BUSY)?
        };
        // A nested parent's program writes its output to a free ring.
        let output = if nested {
            let free = runtime
                .children
                .outputs
                .iter()
                .position(|output| output.child.is_none());
            Some(free.ok_or(TASK_BUSY)?)
        } else {
            None
        };
        Ok((id, slot, mode, file, authority, output))
    })?;
    let result = with_bootstrap(caller_root, |runtime| -> Result<_, u64> {
        let programs = &mut runtime.programs;
        let recycled = programs.allocator.recycled_frames();
        let launch = (|| {
            if let SpawnPayload::Disk {
                address,
                name_length,
                argument_length,
                installed,
            } = payload
            {
                let name_length = usize::try_from(name_length)
                    .ok()
                    .filter(|length| (1..=MAX_NAME).contains(length))
                    .ok_or(TASK_INVALID_FILE_NAME)?;
                let argument_length = usize::try_from(argument_length)
                    .ok()
                    .filter(|&length| length <= MAX_ARGUMENT_BYTES)
                    .ok_or(TASK_BAD_ARGUMENT)?;
                let length = name_length + argument_length;
                let range = UserRange::new(address, length).ok_or(TASK_BAD_ARGUMENT)?;
                let mut packet = [0; MAX_NAME + MAX_ARGUMENT_BYTES];
                let packet = &mut packet[..length];
                runtime
                    .tasks
                    .space_mut(caller)
                    .expect("disk launch caller must be live")
                    .read_user(&mut programs.window, range, packet)?;
                let (name, arguments) = packet.split_at(name_length);
                let name = validated_file_name(name)?;
                let stack = InitialStack::build(name, arguments).ok_or(TASK_BAD_ARGUMENT)?;
                // SAFETY: The BSP gate masks interrupts and owns the controller
                // and launch scratch until the executable is copied.
                let task = unsafe {
                    crate::storage::with_binary_executable(name, installed, |elf| {
                        programs
                            .template
                            .allocate_disk(
                                &mut programs.window,
                                &mut programs.allocator,
                                elf,
                                &stack,
                            )
                            .map_err(|_| TASK_NO_MEMORY)
                    })
                }?;
                return Ok((task, Some(stack)));
            }
            // The buffer supervisor and its workers share the hello image.
            let buffer_worker =
                runtime.program == Program::Buffers && executable == EXECUTABLE_WORKER;
            let template = if let Some((template, _)) = file {
                template
            } else if mode.is_some() && !buffer_worker {
                &programs.template
            } else {
                programs.hello.as_ref().expect("validated child ELF")
            };
            let initial_stack = if let SpawnPayload::Arguments {
                address,
                length,
                access,
            } = payload
            {
                let mut line = [0; MAX_ARGUMENT_BYTES];
                let bytes = if let Some(mode) = desktop_startup(access) {
                    mode.as_bytes()
                } else {
                    let length = usize::try_from(length).map_err(|_| TASK_BAD_ARGUMENT)?;
                    let bytes = line.get_mut(..length).ok_or(TASK_BAD_ARGUMENT)?;
                    runtime
                        .tasks
                        .space_mut(caller)
                        .expect("argument caller must be live")
                        .read_argument_line(&mut programs.window, address, bytes)?;
                    bytes
                };
                let (_, name) = file.expect("argument launch requires a catalog name");
                Some(InitialStack::build(name, bytes).ok_or(TASK_BAD_ARGUMENT)?)
            } else {
                None
            };
            let task = template
                .allocate_with_stack(
                    &mut programs.allocator,
                    &mut programs.window,
                    initial_stack.as_ref(),
                )
                .map_err(|_| TASK_NO_MEMORY)?;
            Ok((task, initial_stack))
        })();
        let (task, initial_stack) = match launch {
            Ok(launch) => launch,
            Err(error) => {
                runtime.expected_returned_frames += programs.allocator.recycled_frames() - recycled;
                return Err(error);
            }
        };
        let owned = task.allocated_frames();
        // A child joins its spawner's domain, or the target of a domain
        // spawn, with every frame of its address space, if that domain may
        // hold them. Otherwise the unused address space returns at once.
        // A supervised child's capability table takes one more frame.
        let extra = match runtime.domains.admit_task(
            programs,
            &mut runtime.tasks,
            slot,
            caller,
            owned as u64,
        ) {
            Ok(extra) => extra,
            Err(status) => {
                assert!(task.retire(), "a new address space is not in use");
                task.reclaim_frames(&mut programs.allocator, &mut programs.window);
                runtime.expected_returned_frames += programs.allocator.recycled_frames() - recycled;
                return Err(status);
            }
        };
        let reused = recycled - programs.allocator.recycled_frames();
        let record = runtime.tasks.task(slot);
        assert!(record.space.is_none() && !runtime.tasks.is_runnable(slot));
        let stack_top = initial_stack
            .as_ref()
            .map_or(STACK_TOP, InitialStack::pointer);
        let context = x86::UserContext::initial(task.entry, stack_top, id, 0);
        let context = match (mode, payload, initial_stack.as_ref()) {
            (Some(mode), SpawnPayload::Legacy(argument), _) => {
                context.with_startup_argument(mode, argument)
            }
            (_, _, Some(stack)) => context.with_startup_argument(0, stack.argv()),
            _ => context,
        };
        let pending = runtime.domains.defer_package
            || (runtime.program == Program::Init && executable == EXECUTABLE_WORKER);
        let record = runtime.tasks.task_mut(slot);
        // Snapshot by value before publication. A short-lived child can
        // finish on an AP before the BSP prints the spawn diagnostic.
        let snapshot = super::task_snapshot(&task);
        record.space = Some(task.in_slot(slot));
        // Loans to APs serve only the domain supervisor's tasks (ADR 0112),
        // so desktop clients stay on the BSP.
        record.pinned = runtime.program == Program::Desktop;
        record.authority = authority;
        record.parent = Some(caller);
        record.child = if pending {
            State::Pending { id, context }
        } else {
            State::Running { id }
        };
        runtime.children.next_id += 1;
        if let Some(index) = output {
            runtime.children.outputs[index] = Output {
                child: Some(slot),
                ..Output::FREE
            };
        }
        runtime.expected_returned_frames += owned + extra - reused;
        let old_grant = take_grant(&mut runtime.children, slot);
        // Publication is the final action. A local owner can start the
        // child before this transaction releases its lifecycle guard.
        if !pending {
            runtime.tasks.admit(slot, context, false);
        }
        Ok((reused, old_grant, snapshot))
    });
    let (reused, old_grant, snapshot) = result?;
    report_revocation(serial, old_grant);
    if matches!(payload, SpawnPayload::Disk { .. }) {
        writeln!(
            serial,
            "Task spawn: id={id} executable=disk reused={reused}"
        )
        .unwrap();
    } else {
        writeln!(
            serial,
            "Task spawn: id={id} executable={executable} reused={reused}"
        )
        .unwrap();
    }
    report_snapshot(serial, slot, snapshot);
    Ok(id)
}

/// Spawn a child from the program's own image with an argument line on the
/// caller's stack.
pub(super) fn spawn_arguments(
    serial: &mut Serial,
    caller_root: u64,
    address: u64,
    length: u64,
) -> Result<u64, u64> {
    spawn(
        serial,
        PARENT_SLOT,
        caller_root,
        0,
        SpawnPayload::Arguments {
            address,
            length,
            access: Access::Ordinary,
        },
    )
}

/// Start the installed package named by the `name_length` bytes at `address`,
/// with the `argument_length` argument bytes after them, for the resource
/// manager. The caller set the target domain (ADR 0131).
pub(super) fn spawn_package(
    serial: &mut Serial,
    caller_root: u64,
    address: u64,
    name_length: u64,
    argument_length: u64,
) -> Result<u64, u64> {
    spawn(
        serial,
        PARENT_SLOT,
        caller_root,
        0,
        SpawnPayload::Disk {
            address,
            name_length,
            argument_length,
            installed: true,
        },
    )
}

/// Cancel the caller's live child `id` with the programs it runs. A wait
/// collects it as cancelled.
fn cancel_child(serial: &mut Serial, caller: usize, caller_root: u64, id: u64) -> Result<u64, u64> {
    let slot = with_runtime(|runtime| {
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        match runtime.tasks.task(slot).child {
            State::Pending { .. } | State::Running { .. } => Ok(slot),
            _ => Err(TASK_NOT_FOUND),
        }
    })?;
    let cancelled = cancel(serial, slot);
    switch_tracked_root(caller_root);
    cancelled.then_some(0).ok_or(TASK_NOT_FOUND)
}

/// Cancel the live children of task `parent`, which retires, and drop the
/// records of all of them: no task is left to collect them.
pub(super) fn orphan(serial: &mut Serial, parent: usize) {
    loop {
        let Some((slot, live)) = with_runtime(|runtime| {
            // Only a child-management role can have started a nested
            // program. Its authority is fixed until retirement.
            if !runtime.authority(parent).contains(Authority::CHILDREN) {
                return None;
            }
            children_of(runtime, parent).next().map(|slot| {
                let live = matches!(
                    runtime.tasks.task(slot).child,
                    State::Pending { .. } | State::Running { .. }
                );
                (slot, live)
            })
        }) else {
            return;
        };
        if live {
            cancel(serial, slot);
        }
        with_runtime_mut(|runtime| {
            let record = runtime.tasks.task_mut(slot);
            record.child = State::Empty;
            record.parent = None;
        });
        collect_slot(slot);
    }
}

/// Cancel the child in task slot `slot` with its domain. A waiting parent
/// collects it as cancelled. The caller restores its own root afterwards.
/// An AP can finish before the BSP reaches this slot. Preserve that
/// completion and report whether cancellation won.
pub(super) fn cancel(serial: &mut Serial, slot: usize) -> bool {
    assert_ne!(
        slot, PARENT_SLOT,
        "the program's first task is never cancelled"
    );
    // The programs a cancelled Terminal runs go first.
    orphan(serial, slot);
    let mut reports = super::buffers::Retirement::new();
    let Some((id, stream)) = with_runtime_mut(|runtime| {
        let id = match runtime.tasks.get(slot)?.child {
            State::Pending { id, .. } | State::Running { id, .. } => id,
            State::Finished { .. } | State::Empty => return None,
        };
        let completion = Completion {
            outcome: TASK_CANCELLED,
            detail: 0,
        };
        let state = if let Some(Waiter {
            mut context,
            detailed,
            ..
        }) = runtime
            .children
            .waiter
            .take_if(|waiter| waiter.slot == slot)
        {
            completion.reply(&mut context, detailed);
            runtime.tasks.set_runnable(PARENT_SLOT, context);
            State::Empty
        } else {
            State::Finished { id, completion }
        };
        runtime.tasks.task_mut(slot).child = state;
        let stream = runtime
            .children
            .stream
            .take_if(|stream| stream.slot == slot);
        report_revocation(serial, take_grant(&mut runtime.children, slot));
        // No AP can enter finish_on_ap between replacing Running and
        // recalling its context. Drop the guard before closing the stream.
        reclaim_locked(runtime, serial, slot, &mut reports);
        collect(runtime, slot);
        Some((id, stream))
    }) else {
        return false;
    };
    if let Some(stream) = stream {
        let _ = stream.data.close();
    }
    reports.write(serial);
    writeln!(serial, "Task cancel: id={id}").unwrap();
    true
}

/// The channel grant of fixed child slot `slot`, taken.
fn take_grant(children: &mut Children, slot: usize) -> Option<Grant> {
    slot.checked_sub(FIRST_CHILD_SLOT)
        .and_then(|child| children.grants.get_mut(child))
        .and_then(Option::take)
}

/// Remove the record of child slot `slot` once it holds nothing: the
/// child has retired and its parent has collected it. A paged record
/// returns its page and the frame charged for it (ADR 0103).
fn collect(runtime: &mut super::Runtime, slot: usize) {
    let record = runtime.tasks.task(slot);
    if record.space.is_some() || !matches!(record.child, State::Empty) {
        return;
    }
    if let Some(index) = output_of(runtime, slot) {
        runtime.children.outputs[index] = Output::FREE;
    }
    if runtime.tasks.is_paged(slot) {
        runtime
            .domains
            .release_record(&mut runtime.programs, &mut runtime.tasks, slot);
    }
}

/// Collect child slot `slot` as [`collect`] does. A paged record's page is
/// scrubbed through the frame window, which needs the bootstrap root, so
/// the runtime enters it and then returns to the root that was active.
fn collect_slot(slot: usize) {
    if slot < super::TASK_COUNT {
        with_runtime_mut(|runtime| collect(runtime, slot));
        return;
    }
    // SAFETY: The BSP runs these transitions in ring zero with IF masked.
    let root = unsafe { x86::active_root() };
    with_bootstrap(root, |runtime| collect(runtime, slot));
}

/// The task slot of a pending or running child.
pub(super) fn live_slot(runtime: &super::Runtime, id: u64) -> Option<usize> {
    child_slots(runtime).find(|&slot| {
        matches!(
            runtime.tasks.task(slot).child,
            State::Pending { id: live, .. } | State::Running { id: live, .. } if live == id
        )
    })
}

/// The slot of task `parent`'s child with identity `id`, live or finished.
fn slot_of(runtime: &super::Runtime, parent: usize, id: u64) -> Option<usize> {
    children_of(runtime, parent).find(|&slot| runtime.tasks.task(slot).child.id() == Some(id))
}

fn grant_ipc(serial: &mut Serial, id: u64) -> Result<u64, u64> {
    let base = with_runtime_mut(|runtime| -> Result<u64, u64> {
        if runtime.program != Program::Init {
            return Err(TASK_DENIED);
        }
        let slot = slot_of(runtime, PARENT_SLOT, id).ok_or(TASK_NOT_FOUND)?;
        let child = slot - FIRST_CHILD_SLOT;
        if runtime.children.grants[child].is_some() {
            return Err(TASK_BUSY);
        }
        let State::Pending { context, .. } = &mut runtime.tasks.task_mut(slot).child else {
            return Err(TASK_DENIED);
        };
        let grant = Grant::new(id).ok_or(TASK_BUSY)?;
        let base = grant.base;
        context.set_value(base);
        runtime.children.grants[child] = Some(grant);
        Ok(base)
    })?;
    writeln!(serial, "IPC granted: id={id} base=0x{base:x}").unwrap();
    Ok(base)
}

pub(super) fn ipc(task: usize, context: &mut x86::UserContext) {
    let (handle, value) = context.arguments();
    let operation = context.operation();
    let parent = task == PARENT_SLOT;
    let (reply, revoked, report) = with_runtime_mut(|runtime| {
        let Some((child, grant)) = runtime
            .children
            .grants
            .iter_mut()
            .enumerate()
            .filter_map(|(child, grant)| Some((child, grant.as_mut()?)))
            .find(|(_, grant)| grant.contains(handle))
        else {
            return (Reply::status(DENIED), None, parent);
        };
        if !parent && task != FIRST_CHILD_SLOT + child {
            return (Reply::status(DENIED), None, true);
        }
        let reply = grant.call(parent, operation, handle, value);
        if parent
            && operation == SEND
            && reply.status == OK
            && let State::Pending { id, context } =
                runtime.tasks.task(FIRST_CHILD_SLOT + child).child
        {
            runtime
                .tasks
                .set_runnable(FIRST_CHILD_SLOT + child, context);
            let record = runtime.tasks.task_mut(FIRST_CHILD_SLOT + child);
            record.child = State::Running { id };
        }
        let revoked = if grant.drained(parent, handle, reply) {
            runtime.children.grants[child].take()
        } else {
            None
        };
        (reply, revoked, true)
    });
    context.set_ipc_reply(reply);
    if !report {
        return;
    }
    // SAFETY: The sole CPU owns the initialized UART with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    writeln!(
        serial,
        "Child IPC: slot={} op={operation} handle=0x{handle:x} status={} value=0x{:x}",
        task + 1,
        reply.status,
        reply.value
    )
    .unwrap();
    report_revocation(&mut serial, revoked);
}

pub(super) fn finish_channel(serial: &mut Serial, slot: usize, clean: bool) {
    if let Some(stream) = with_runtime_mut(|runtime| take_stream(&mut runtime.children, slot, None))
    {
        let _ = stream.close();
    }
    let revoked = with_runtime_mut(|runtime| finish_grant(runtime, slot, clean));
    report_revocation(serial, revoked);
}

/// End child `slot`'s staging and IPC grant, under the kernel lock. Return
/// the grant an unclean end revokes.
fn finish_grant(runtime: &mut super::Runtime, slot: usize, clean: bool) -> Option<Grant> {
    runtime.children.staging.retire(slot);
    let grant = slot
        .checked_sub(FIRST_CHILD_SLOT)
        .and_then(|child| runtime.children.grants.get_mut(child))?;
    if clean {
        if let Some(grant) = grant {
            grant.finish();
        }
        None
    } else {
        grant.take()
    }
}

/// Whether child `slot` holds a TCP stream, whose close needs the BSP's
/// network driver.
pub(super) fn holds_stream(runtime: &super::Runtime, slot: usize) -> bool {
    runtime
        .children
        .stream
        .as_ref()
        .is_some_and(|stream| stream.slot == slot)
}

/// End child `slot`, which exited on AP and was retired, under the kernel
/// lock that the AP holds: its channel, its completion for the parent and
/// its slot (ADR 0120). The AP is on the bootstrap root.
pub(super) fn finish_on_ap(
    runtime: &mut super::Runtime,
    serial: &mut Serial,
    slot: usize,
    clean: bool,
    completion: Completion,
) {
    report_revocation(serial, finish_grant(runtime, slot, clean));
    super::retire_on_ap(runtime, serial, slot);
    if record_completion(runtime, slot, completion) {
        collect(runtime, slot);
    }
}

/// Record child `slot`'s completion under the kernel lock: answer the
/// parent's wait for it, or keep it. Return whether the parent took it.
fn record_completion(runtime: &mut super::Runtime, slot: usize, completion: Completion) -> bool {
    let state = &mut runtime.tasks.task_mut(slot).child;
    let State::Running { id, .. } = mem::replace(state, State::Empty) else {
        panic!("missing active child");
    };
    let waited = if let Some(Waiter {
        mut context,
        detailed,
        ..
    }) = runtime
        .children
        .waiter
        .take_if(|waiter| waiter.slot == slot)
    {
        completion.reply(&mut context, detailed);
        runtime.tasks.set_runnable(PARENT_SLOT, context);
        true
    } else {
        runtime.tasks.task_mut(slot).child = State::Finished { id, completion };
        false
    };
    report_completion(id, completion);
    waited
}

fn report_completion(id: u64, completion: Completion) {
    let state = match completion.outcome {
        TASK_EXITED => "exited",
        TASK_FAILED => "failed",
        TASK_FAULTED => "faulted",
        _ => unreachable!(),
    };
    // SAFETY: The caller is in ring zero with interrupts masked, and
    // formatted writes hold COM1's transmit lock on any CPU.
    writeln!(
        unsafe { Serial::use_initialized() },
        "Task child: id={id} {state}"
    )
    .unwrap();
}

fn report_revocation(serial: &mut Serial, grant: Option<Grant>) {
    if let Some(grant) = grant {
        writeln!(
            serial,
            "IPC revoked: id={} base=0x{:x}",
            grant.id, grant.base
        )
        .unwrap();
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "A blocked wait returns the complete next frame without allocation"
)]
enum Wait {
    Ready(Completion),
    Blocked(super::Next),
}

fn wait(
    serial: &mut Serial,
    caller: usize,
    context: &x86::UserContext,
    id: u64,
) -> Result<Wait, u64> {
    let detailed = context.operation() == TASK_WAIT_DETAIL;
    let mut output = None;
    let (result, slot) = with_runtime_mut(|runtime| -> Result<(Wait, usize), u64> {
        let authority = runtime.authority(caller);
        // The desktop server polls its clients, and a nested parent its
        // programs. Only the program's first task blocks, since the one
        // waiter wakes that slot; the shell and the desktop session's init
        // block on a detailed wait.
        let nested = !is_leader(runtime, caller);
        let poll =
            nested || caller != PARENT_SLOT || (detailed && authority.contains(Authority::DESKTOP));
        if detailed
            && !authority.contains(Authority::SHELL)
            && !authority.contains(Authority::SESSIONS)
            && !poll
        {
            return Err(TASK_DENIED);
        }
        let slot = slot_of(runtime, caller, id).ok_or(TASK_NOT_FOUND)?;
        let wait = match runtime.tasks.task(slot).child {
            // The parent reads all of a program's output before it collects
            // the program.
            State::Finished { .. } if output_pending(runtime, slot) => Err(TASK_BUSY),
            State::Finished { completion, .. } => {
                runtime.tasks.task_mut(slot).child = State::Empty;
                output = output_of(runtime, slot).map(|index| {
                    let output = &runtime.children.outputs[index];
                    (output.total, output.waits, output.input_total)
                });
                Ok(Wait::Ready(completion))
            }
            State::Running { .. } if poll => Err(TASK_BUSY),
            State::Running { .. } => {
                assert!(
                    runtime.children.waiter.is_none() && !runtime.tasks.is_runnable(PARENT_SLOT)
                );
                runtime.children.waiter = Some(Waiter {
                    slot,
                    detailed,
                    context: *context,
                });
                // The child runs next, unless it waits on a mailbox; then
                // any task that can run does (ADR 0114, ADR 0115).
                Ok(Wait::Blocked(match runtime.take_runnable(slot) {
                    Some((root, next)) => {
                        super::activate_selected(runtime, slot, root);
                        super::Next::Run(next, super::CpuMask::EMPTY)
                    }
                    None => runtime.take_or_idle(),
                }))
            }
            State::Pending { .. } => Err(TASK_BUSY),
            State::Empty => unreachable!(),
        };
        Ok((wait?, slot))
    })?;
    if matches!(result, Wait::Blocked(_)) {
        writeln!(serial, "Task wait: id={id} blocked").unwrap();
    } else {
        collect_slot(slot);
        writeln!(serial, "Task wait: id={id} collected").unwrap();
        if let Some((bytes, waits, input)) = output {
            writeln!(
                serial,
                "Task output: id={id} bytes={bytes} waits={waits} input={input}"
            )
            .unwrap();
        }
    }
    Ok(result)
}

pub(super) fn complete(_serial: &mut Serial, slot: usize, completion: Completion) {
    if with_runtime_mut(|runtime| record_completion(runtime, slot, completion)) {
        collect_slot(slot);
    }
}

pub(super) fn cancel_all(serial: &mut Serial) {
    let stream = with_runtime_mut(|runtime| {
        runtime.children.staging = repository::Staging::new();
        runtime.children.outputs = [Output::FREE; OUTPUTS];
        runtime.children.stream.take()
    });
    if let Some(stream) = stream {
        let _ = stream.data.close();
    }
    // The retired parent can no longer spawn. APs can complete tasks
    // but cannot create replacements. Snapshot indices, never references
    // into object pages, and revalidate under each retirement guard.
    let slots = with_runtime(|runtime| super::domains::collect_slots(child_slots(runtime)));
    for slot in slots.iter() {
        let mut reports = super::buffers::Retirement::new();
        let cancelled = with_runtime_mut(|runtime| {
            assert!(runtime.children.waiter.is_none());
            let record = runtime.tasks.get_mut(slot)?;
            let state = mem::replace(&mut record.child, State::Empty);
            report_revocation(serial, take_grant(&mut runtime.children, slot));
            let id = match state {
                State::Pending { id, .. } | State::Running { id, .. } => {
                    reclaim_locked(runtime, serial, slot, &mut reports);
                    Some(id)
                }
                State::Finished { .. } | State::Empty => None,
            };
            // Parent retirement already installed the bootstrap root.
            collect(runtime, slot);
            id
        });
        reports.write(serial);
        if let Some(id) = cancelled {
            writeln!(serial, "Task cancel: id={id}").unwrap();
        }
    }
}

pub(super) fn yield_task(context: &mut x86::UserContext, current: usize) {
    crate::paging::note_preemption(current, false);
    set_reply(context, TASK_OK, 0);
    #[cfg(feature = "lock-profile")]
    let mut dispatch = super::rotation::Dispatch::begin(false);
    if super::rotation::switch(current, context, false) {
        return;
    }
    // No replacement at this snapshot. An enqueue racing the check
    // remains visible to the next yield or PIT tick.
    // A supervisor may yield to a shared AP's guaranteed queue.
    let assist = current == PARENT_SLOT && super::guaranteed_work();
    if (current < super::TASK_COUNT && !assist && super::slots::Tasks::bsp_queue_is_empty())
        || (!super::rotation::active() && super::queues_empty())
    {
        #[cfg(feature = "dispatch-check")]
        super::attempts::verify(super::BOOTSTRAP_CPU_SLOT);
        return;
    }
    let (next, decision) = with_runtime_mut(|runtime| {
        let selected = runtime.take_next().or_else(|| {
            if !assist {
                return None;
            }
            let (slot, next) = runtime.tasks.take_peer(true)?;
            Some((slot, runtime.task(slot).root(), next))
        });
        let Some((slot, root, next)) = selected else {
            let decision = runtime.hand_off(current, *context);
            // Only a voluntary handoff predicts another cooperative
            // turn. Never reserve a second worker on PIT or idle entry.
            if let Some(super::Next::Run(..)) = &decision {
                let worker = runtime
                    .current(super::BOOTSTRAP_CPU_SLOT)
                    .expect("selected worker");
                super::rotation::admit_workers(runtime, worker);
            }
            #[cfg(feature = "lock-profile")]
            dispatch.no_selection(current, decision.is_some(), false);
            return (None, decision);
        };
        #[cfg(feature = "lock-profile")]
        dispatch.selected(current, slot);
        let task_id = if slot == PARENT_SLOT {
            1
        } else {
            runtime
                .tasks
                .task(slot)
                .child
                .id()
                .expect("runnable child has an identity")
        };
        context.set_value(task_id);
        runtime.tasks.set_runnable(current, *context);
        let quiet = matches!(
            runtime.program,
            Program::Desktop
                | Program::Domains
                | Program::Tenants
                | Program::Cpu
                | Program::Namespaces
                | Program::Disk
                | Program::Io
                | Program::Manager
        );
        super::activate_selected(runtime, slot, root);
        // A yield also offers runnable tasks to idle APs (ADR 0112).
        let offered = runtime.tasks.lend();
        super::rotation::admit(runtime, current, slot);
        (
            Some((task_id, quiet)),
            Some(super::Next::Run(next, offered)),
        )
    });
    let Some(decision) = decision else { return };
    *context = super::next_for_bsp(decision).expect("the yielding task is live");
    if let Some((task_id, quiet)) = next {
        #[cfg(feature = "dispatch-check")]
        if super::bsp::local() {
            super::attempts::verify(super::BOOTSTRAP_CPU_SLOT);
        }
        // The desktop server yields whenever it is idle; do not log those.
        if current == PARENT_SLOT && !quiet {
            // SAFETY: The sole CPU owns the initialized UART with interrupts masked.
            let mut serial = unsafe { Serial::use_initialized() };
            writeln!(serial, "Task yield: init scheduled id={task_id}").unwrap();
        }
    }
}
