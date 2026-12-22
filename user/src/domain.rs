//! Resource domains and the task operations a domain supervisor needs (ADR
//! 0094). A task names domains by its capability slots: slot 0 holds its own
//! domain, or the root for the domain supervisor.

use core::arch::asm;
use nova_abi::domains::Resource;
use nova_abi::user::{
    self, TASK_CONTROL_VECTOR, TASK_DOMAIN_CONFIGURE, TASK_DOMAIN_CREATE, TASK_DOMAIN_DESTROY,
    TASK_DOMAIN_MEMORY, TASK_DOMAIN_QUERY, TASK_DOMAIN_QUOTAS, TASK_DOMAIN_SPAWN, TASK_OK,
};

/// What a domain capability shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Usage {
    /// Live tasks in the domain and below it.
    pub tasks: u64,
    /// Domains in the subtree, the domain itself included.
    pub domains: u64,
    /// The capability's rights, from `nova_abi::domains::rights`.
    pub rights: u8,
}

fn control(operation: u64, first: u64, second: u64, third: u64) -> (u64, u64, u64) {
    let status: u64;
    let value: u64;
    let detail: u64;
    // SAFETY: The task-control gate takes the operation in RAX and arguments
    // in RDI, RSI and RDX, returns in RAX, RDX and RSI and preserves the
    // other registers. The arguments are plain values or addresses that the
    // kernel validates.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") first,
            inlateout("rsi") second => detail,
            inlateout("rdx") third => value,
            options(nostack, preserves_flags),
        );
    }
    (status, value, detail)
}

fn result((status, value, detail): (u64, u64, u64)) -> Result<(u64, u64), u64> {
    if status == TASK_OK {
        Ok((value, detail))
    } else {
        Err(status)
    }
}

/// Create a child of the domain in `slot`. Return the new capability's slot
/// and the new domain's index.
pub fn create(slot: u64) -> Result<(u64, u64), u64> {
    result(control(TASK_DOMAIN_CREATE, slot, 0, 0))
}

/// Empty capability slot `slot` without destroying its domain (ADR 0099).
pub fn release(slot: u64) -> Result<(), u64> {
    result(control(user::TASK_DOMAIN_RELEASE, slot, 0, 0)).map(|_| ())
}

/// Destroy the domain in `slot` with everything below it. Return the tasks
/// cancelled and the domains removed.
pub fn destroy(slot: u64) -> Result<(u64, u64), u64> {
    result(control(TASK_DOMAIN_DESTROY, slot, 0, 0))
}

/// Read the usage of the domain in `slot`.
pub fn query(slot: u64) -> Result<Usage, u64> {
    let (tasks, detail) = result(control(TASK_DOMAIN_QUERY, slot, 0, 0))?;
    Ok(Usage {
        tasks,
        domains: detail >> 8,
        rights: detail as u8,
    })
}

/// The units of one resource, frames by default, charged to the domain in
/// `slot`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Memory {
    /// Units charged to the domain and every domain below it.
    pub total: u64,
    /// Units charged to the domain itself.
    pub own: u64,
}

/// Read the frames charged to the domain in `slot` (ADR 0095).
pub fn memory(slot: u64) -> Result<Memory, u64> {
    charged(Resource::Frames, slot)
}

/// Read the units of `resource` charged to the domain in `slot` (ADR 0097).
pub fn charged(resource: Resource, slot: u64) -> Result<Memory, u64> {
    let (total, own) = result(control(TASK_DOMAIN_MEMORY, resource.encode(slot), 0, 0))?;
    Ok(Memory { total, own })
}

/// The CPU time of a domain, in nanoseconds (ADR 0121).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Time {
    /// Time of the domain and every domain below it.
    pub total: u64,
    /// Time of the domain itself, with the descendants it outlived.
    pub own: u64,
}

/// Read the CPU time of the domain in `slot`: its retired tasks, its live
/// tasks up to their last release of a CPU, and its freed descendants.
pub fn time(slot: u64) -> Result<Time, u64> {
    let (total, own) = result(control(user::TASK_DOMAIN_TIME, slot, 0, 0))?;
    Ok(Time { total, own })
}

/// Set the CPU guarantee and limit of the domain in `slot`, in
/// microseconds of CPU time per period (ADR 0122).
pub fn configure_cpu(slot: u64, guarantee: u64, limit: u64) -> Result<(), u64> {
    result(control(user::TASK_DOMAIN_CPU, slot, guarantee, limit)).map(|_| ())
}

/// Read the CPU guarantee and limit of the domain in `slot`, in
/// microseconds per period.
pub fn cpu_quotas(slot: u64) -> Result<Quotas, u64> {
    let (guarantee, limit) = result(control(user::TASK_DOMAIN_CPU_QUOTAS, slot, 0, 0))?;
    Ok(Quotas { guarantee, limit })
}

/// Nanoseconds since the kernel calibrated its time source.
pub fn clock() -> Result<u64, u64> {
    result(control(user::TASK_CLOCK, 0, 0, 0)).map(|(value, _)| value)
}

/// A domain's guarantee and limit of one resource.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quotas {
    pub guarantee: u64,
    pub limit: u64,
}

/// Set the memory guarantee and limit, in frames, of the domain in `slot`
/// (ADR 0096).
pub fn configure(slot: u64, guarantee: u64, limit: u64) -> Result<(), u64> {
    configure_resource(Resource::Frames, slot, guarantee, limit)
}

/// Set the guarantee and limit of `resource` for the domain in `slot` (ADR
/// 0097).
pub fn configure_resource(
    resource: Resource,
    slot: u64,
    guarantee: u64,
    limit: u64,
) -> Result<(), u64> {
    result(control(
        TASK_DOMAIN_CONFIGURE,
        resource.encode(slot),
        guarantee,
        limit,
    ))
    .map(|_| ())
}

/// Read the memory guarantee and limit of the domain in `slot`.
pub fn quotas(slot: u64) -> Result<Quotas, u64> {
    quotas_of(Resource::Frames, slot)
}

/// Read the guarantee and limit of `resource` for the domain in `slot`.
pub fn quotas_of(resource: Resource, slot: u64) -> Result<Quotas, u64> {
    let (guarantee, limit) = result(control(TASK_DOMAIN_QUOTAS, resource.encode(slot), 0, 0))?;
    Ok(Quotas { guarantee, limit })
}

/// Create a zero-filled shared buffer of `pages`, charged to this task's
/// domain, and return its address.
pub fn create_buffer(pages: u64) -> Result<u64, u64> {
    result(control(user::TASK_BUFFER_CREATE, pages, 0, 0)).map(|(address, _)| address)
}

/// Grant the buffer at `address` read-only to the live child `id`, charged
/// to the child's domain, and return its address there.
pub fn grant_buffer(id: u64, address: u64) -> Result<u64, u64> {
    result(control(
        user::TASK_BUFFER_GRANT,
        id,
        address,
        nova_abi::buffers::READ,
    ))
    .map(|(address, _)| address)
}

/// Destroy the buffer at `address` and return its frames.
pub fn destroy_buffer(address: u64) -> Result<(), u64> {
    result(control(user::TASK_BUFFER_DESTROY, address, 0, 0)).map(|_| ())
}

/// Add `pages` to this task's heap and return the heap's end before them.
pub fn grow_heap(pages: u64) -> Result<u64, u64> {
    result(control(user::TASK_HEAP_GROW, pages, 0, 0)).map(|(address, _)| address)
}

/// Start a child from this task's own image in the domain in `slot`, with
/// these argument bytes. Return its task ID.
/// Return `pages` pages at the top of the heap.
pub fn shrink_heap(pages: u64) -> Result<(), u64> {
    result(control(user::TASK_HEAP_SHRINK, pages, 0, 0)).map(|_| ())
}

pub fn spawn(slot: u64, arguments: &str) -> Result<u64, u64> {
    let mut line = [0_u8; nova_abi::args::MAX_ARGUMENT_BYTES];
    let bytes = arguments.as_bytes();
    let line = line.get_mut(..bytes.len()).ok_or(user::TASK_BAD_ARGUMENT)?;
    line.copy_from_slice(bytes);
    let address = line.as_ptr().addr() as u64;
    let result = result(control(
        TASK_DOMAIN_SPAWN,
        slot,
        address,
        bytes.len() as u64,
    ));
    // Keep the bytes alive until the kernel has copied them.
    core::hint::black_box(line);
    result.map(|(id, _)| id)
}

/// Wait for child `id` and return its outcome: exited, faulted, failed or
/// cancelled.
pub fn wait(id: u64) -> Result<u64, u64> {
    result(control(user::TASK_WAIT, id, 0, 0)).map(|(outcome, _)| outcome)
}

/// Let another task run.
pub fn yield_now() {
    let _ = control(user::TASK_YIELD, 0, 0, 0);
}

/// Create a mailbox charged to the domain in `slot`, and return its handle
/// (ADR 0104).
pub fn create_mailbox(slot: u64) -> Result<u64, u64> {
    result(control(user::TASK_MAILBOX_CREATE, slot, 0, 0)).map(|(handle, _)| handle)
}

/// Grant the child `id` the `rights` of the mailbox `handle`.
pub fn grant_mailbox(handle: u64, id: u64, rights: u64) -> Result<(), u64> {
    result(control(user::TASK_MAILBOX_GRANT, handle, id, rights)).map(|_| ())
}

/// Send `value` to the mailbox `handle`.
pub fn send(handle: u64, value: u64) -> Result<(), u64> {
    result(control(user::TASK_MAILBOX_SEND, handle, value, 0)).map(|_| ())
}

/// Take the pending value of the mailbox `handle`.
pub fn receive(handle: u64) -> Result<u64, u64> {
    result(control(user::TASK_MAILBOX_RECEIVE, handle, 0, 0)).map(|(value, _)| value)
}

/// Take the pending value of the mailbox `handle`, waiting while it is
/// empty (ADR 0114).
pub fn wait_receive(handle: u64) -> Result<u64, u64> {
    result(control(user::TASK_MAILBOX_WAIT, handle, 0, 0)).map(|(value, _)| value)
}

/// Join the FIFO of receivers. An existing exclusive wait refuses sharing.
pub fn wait_queued(handle: u64) -> Result<u64, u64> {
    result(control(user::TASK_MAILBOX_WAIT_QUEUE, handle, 0, 0)).map(|(value, _)| value)
}

/// Destroy the mailbox `handle` and revoke its grants.
pub fn destroy_mailbox(handle: u64) -> Result<(), u64> {
    result(control(user::TASK_MAILBOX_DESTROY, handle, 0, 0)).map(|_| ())
}

/// Set the CPU weight of the domain in `slot`, or only read it with zero,
/// and return the weight in effect (ADR 0124).
pub fn cpu_weight(slot: u64, weight: u64) -> Result<u64, u64> {
    result(control(user::TASK_DOMAIN_CPU_WEIGHT, slot, weight, 0)).map(|(value, _)| value)
}

/// Dedicate `cores` whole cores to the tenant in `slot`, or release its set
/// with zero, and return the logical CPUs of the set in effect (ADR 0125).
pub fn cpu_set(slot: u64, cores: u64) -> Result<u64, u64> {
    result(control(user::TASK_DOMAIN_CPU_SET, slot, cores, 0)).map(|(value, _)| value)
}

/// Bind the tenant in `slot` to the directory at `path`, a `/data/...` path
/// in the namespace the tenant has in effect, with records owned by
/// `owner`. Return the directory's identity (ADR 0128).
pub fn namespace(slot: u64, path: &str, owner: u64) -> Result<u64, u64> {
    let mut packet = [0_u8; nova_abi::vfs::MAX_PATH];
    let bytes = path.as_bytes();
    let packet = packet
        .get_mut(..bytes.len())
        .ok_or(user::TASK_INVALID_FILE_NAME)?;
    packet.copy_from_slice(bytes);
    let selector = slot | (bytes.len() as u64) << 8;
    let address = packet.as_ptr().addr() as u64;
    let result = result(control(
        user::TASK_DOMAIN_NAMESPACE,
        selector,
        address,
        owner,
    ));
    // Keep the bytes alive until the kernel has copied them.
    core::hint::black_box(packet);
    result.map(|(id, _)| id)
}

/// Set the disk quota of the tenant in `slot`: for `user::DISK_BLOCKS` a
/// guarantee and limit in 4 KiB blocks, for `user::DISK_RECORDS` a limit of
/// records with a zero guarantee (ADR 0129).
pub fn disk(slot: u64, resource: u64, guarantee: u64, limit: u64) -> Result<(), u64> {
    result(control(
        user::TASK_DOMAIN_DISK,
        slot | resource << 8,
        guarantee,
        limit,
    ))
    .map(|_| ())
}

/// What the namespace owner of the domain in `slot` uses of `resource`,
/// and its limit (ADR 0129).
pub fn disk_usage(slot: u64, resource: u64) -> Result<(u64, u64), u64> {
    result(control(
        user::TASK_DOMAIN_DISK_USAGE,
        slot | resource << 8,
        0,
        0,
    ))
}

/// Set the disk I/O guarantee and limit per period of the domain in `slot`
/// in `unit` (`user::IO_REQUESTS` or `user::IO_SECTORS`), a zero limit for
/// none; on the root, the device's capacity with a zero limit (ADR 0130).
pub fn io(slot: u64, unit: u64, guarantee: u64, limit: u64) -> Result<(), u64> {
    result(control(
        user::TASK_DOMAIN_IO,
        slot | unit << 8,
        guarantee,
        limit,
    ))
    .map(|_| ())
}

/// What the subtree of the domain in `slot` used of `unit` in all, and in
/// its busiest period (ADR 0130).
pub fn io_usage(slot: u64, unit: u64) -> Result<(u64, u64), u64> {
    result(control(user::TASK_DOMAIN_IO_USAGE, slot | unit << 8, 0, 0))
}

/// Start the installed package `name` with `arguments` in the tenant in
/// `slot`, for the resource manager. Return the task ID (ADR 0131).
pub fn spawn_package(slot: u64, name: &str, arguments: &str) -> Result<u64, u64> {
    launch(slot, name, arguments, 0)
}

pub fn spawn_pending(slot: u64, name: &str, arguments: &str) -> Result<u64, u64> {
    launch(slot, name, arguments, user::MANAGER_PENDING)
}

pub fn manager_commit(
    slot: u64,
    pending: u64,
    packet: &[u64; user::MANAGER_WORDS],
) -> Result<(), u64> {
    let result = result(control(
        user::TASK_MANAGER_COMMIT,
        slot,
        packet.as_ptr().addr() as u64,
        pending,
    ));
    core::hint::black_box(packet);
    result.map(|_| ())
}

fn launch(slot: u64, name: &str, arguments: &str, flags: u64) -> Result<u64, u64> {
    let mut packet = [0_u8; nova_abi::package::MAX_NAME + nova_abi::args::MAX_ARGUMENT_BYTES];
    let (name, arguments) = (name.as_bytes(), arguments.as_bytes());
    let length = name.len() + arguments.len();
    if name.len() > nova_abi::package::MAX_NAME
        || arguments.len() > nova_abi::args::MAX_ARGUMENT_BYTES
    {
        return Err(user::TASK_BAD_ARGUMENT);
    }
    packet[..name.len()].copy_from_slice(name);
    packet[name.len()..length].copy_from_slice(arguments);
    let lengths = flags | name.len() as u64 | (arguments.len() as u64) << 16;
    let address = packet.as_ptr().addr() as u64;
    let result = result(control(
        user::TASK_DOMAIN_SPAWN_PACKAGE,
        slot,
        address,
        lengths,
    ));
    // Keep the bytes alive until the kernel has copied them.
    core::hint::black_box(packet);
    result.map(|(id, _)| id)
}

/// Wait for a console byte when the manager is the only live task.
pub fn wait_console() -> Result<u8, u64> {
    result(control(user::TASK_READ_CONSOLE, 0, 0, 0)).map(|(byte, _)| byte as u8)
}

/// The next byte of console input, if one waits, for the resource manager
/// (ADR 0131).
pub fn poll_console() -> Result<Option<u8>, u64> {
    match result(control(user::TASK_CONSOLE_POLL, 0, 0, 0)) {
        Ok((byte, _)) => Ok(Some(byte as u8)),
        Err(user::TASK_EMPTY) => Ok(None),
        Err(status) => Err(status),
    }
}

#[cfg(feature = "benchmark")]
pub fn profile(enabled: bool) -> Result<(), u64> {
    result(control(92, u64::from(enabled), 0, 0)).map(|_| ())
}

#[cfg(feature = "storage-progress")]
pub fn progress(op: u64) -> Result<u64, u64> {
    result(control(92, op, 0, 0)).map(|v| v.0)
}

#[cfg(feature = "period-probe")]
pub fn observe(slot: u64, start: u64, end: u64) -> Result<u64, u64> {
    result(control(93, slot, start, end)).map(|pair| pair.0)
}
