//! Resource domains and the task operations a domain supervisor needs (ADR
//! 0094). A task names domains by its capability slots: slot 0 holds its own
//! domain, or the root for the domain supervisor.

use core::arch::asm;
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
        domains: detail & 0xff,
        rights: (detail >> 8) as u8,
    })
}

/// The frames charged to the domain in `slot`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Memory {
    /// Frames charged to the domain and every domain below it.
    pub total: u64,
    /// Frames charged to the domain itself.
    pub own: u64,
}

/// Read the frames charged to the domain in `slot` (ADR 0095).
pub fn memory(slot: u64) -> Result<Memory, u64> {
    let (total, own) = result(control(TASK_DOMAIN_MEMORY, slot, 0, 0))?;
    Ok(Memory { total, own })
}

/// A domain's memory guarantee and limit, in frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quotas {
    pub guarantee: u64,
    pub limit: u64,
}

/// Set the memory guarantee and limit of the domain in `slot` (ADR 0096).
pub fn configure(slot: u64, guarantee: u64, limit: u64) -> Result<(), u64> {
    result(control(TASK_DOMAIN_CONFIGURE, slot, guarantee, limit)).map(|_| ())
}

/// Read the memory guarantee and limit of the domain in `slot`.
pub fn quotas(slot: u64) -> Result<Quotas, u64> {
    let (guarantee, limit) = result(control(TASK_DOMAIN_QUOTAS, slot, 0, 0))?;
    Ok(Quotas { guarantee, limit })
}

/// Create a zero-filled shared buffer of `pages`, charged to this task's
/// domain, and return its address.
pub fn create_buffer(pages: u64) -> Result<u64, u64> {
    result(control(user::TASK_BUFFER_CREATE, pages, 0, 0)).map(|(address, _)| address)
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
