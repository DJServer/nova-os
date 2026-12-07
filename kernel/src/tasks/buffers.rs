//! Revocable shared buffers between a supervisor and its children.
//!
//! The supervisor owns each buffer and maps it read-write. A grant maps the
//! same frames into one child, read-only or read-write. Revocation, buffer
//! destruction and task retirement remove the mappings, and the frames are
//! scrubbed and returned only after no page table maps them. The BSP owns the
//! table as part of the runtime. See ADR 0083.

use core::fmt::Write;
use nova_abi::{
    PhysicalFrame,
    buffers::{self, MAX_PAGES},
    domains::Resource,
    user::{TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_NOT_FOUND},
};
use nova_hal::{Serial, x86};

use super::{
    Runtime, TASK_COUNT, children, enter_bootstrap_root, switch_tracked_root, with_runtime_mut,
};
use crate::paging;

pub(super) use nova_abi::buffers::CAPACITY;

pub(super) struct Buffers {
    entries: [Option<Buffer>; CAPACITY],
}

struct Buffer {
    owner: usize,
    /// The domain slot charged for the buffer's frames: the owner's domain
    /// when it was created (ADR 0095).
    domain: usize,
    /// The owner's mapping, which also names the buffer to its owner.
    address: u64,
    frames: [Option<PhysicalFrame>; MAX_PAGES],
    pages: usize,
    grants: [Option<Grant>; TASK_COUNT],
}

#[derive(Clone, Copy)]
struct Grant {
    id: u64,
    address: u64,
    writable: bool,
    /// The domain slot charged for the grant: the grantee's domain when it
    /// was granted (ADR 0097).
    domain: usize,
}

impl Buffer {
    fn addresses(&self) -> [u64; MAX_PAGES] {
        self.frames
            .each_ref()
            .map(|frame| frame.as_ref().map_or(0, PhysicalFrame::start))
    }
}

impl Buffers {
    pub(super) const fn new() -> Self {
        Self {
            entries: [const { None }; CAPACITY],
        }
    }

    fn owned(&mut self, owner: usize, address: u64) -> Result<&mut Buffer, u64> {
        self.entries
            .iter_mut()
            .flatten()
            .find(|buffer| buffer.owner == owner && buffer.address == address)
            .ok_or(TASK_NOT_FOUND)
    }
}

/// Serve a buffer operation from the supervisor in slot `caller`.
pub(super) fn control(
    serial: &mut Serial,
    caller: usize,
    caller_root: u64,
    operation: u64,
    context: &x86::UserContext,
) -> Result<u64, u64> {
    if !super::with_runtime(|runtime| runtime.program.shares_buffers()) {
        return Err(TASK_DENIED);
    }
    let (first, second) = context.arguments();
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| match operation {
        nova_abi::user::TASK_BUFFER_CREATE => create(runtime, caller, first),
        nova_abi::user::TASK_BUFFER_GRANT => grant(runtime, caller, first, second, context.value()),
        nova_abi::user::TASK_BUFFER_REVOKE => revoke(runtime, caller, first, second),
        nova_abi::user::TASK_BUFFER_DESTROY => destroy(runtime, caller, first),
        _ => unreachable!(),
    });
    switch_tracked_root(caller_root);
    let (value, report) = result?;
    report.write(serial);
    Ok(value)
}

/// What a successful operation reports on the serial console.
enum Report {
    Create {
        address: u64,
        pages: usize,
        reused: usize,
    },
    Grant {
        id: u64,
        address: u64,
        writable: bool,
    },
    Revoke {
        id: u64,
        address: u64,
    },
    Destroy {
        address: u64,
        frames: usize,
        revoked: usize,
    },
}

impl Report {
    fn write(self, serial: &mut Serial) {
        match self {
            Self::Create {
                address,
                pages,
                reused,
            } => writeln!(
                serial,
                "Buffer create: address=0x{address:x} pages={pages} reused={reused}"
            ),
            Self::Grant {
                id,
                address,
                writable,
            } => writeln!(
                serial,
                "Buffer grant: id={id} address=0x{address:x} rights={}",
                if writable { "rw" } else { "r" }
            ),
            Self::Revoke { id, address } => {
                writeln!(serial, "Buffer revoke: id={id} address=0x{address:x}")
            }
            Self::Destroy {
                address,
                frames,
                revoked,
            } => writeln!(
                serial,
                "Buffer destroy: address=0x{address:x} revoked={revoked} frames={frames}"
            ),
        }
        .unwrap();
    }
}

fn create(runtime: &mut Runtime, owner: usize, pages: u64) -> Result<(u64, Report), u64> {
    let pages = buffers::pages(pages).ok_or(TASK_BAD_ARGUMENT)?;
    // The creator's domain pays for the buffer however many tasks map it,
    // so it must admit a buffer and the pages first.
    let domain = runtime.domains.domain_of(owner);
    runtime.domains.admit(Resource::Buffers, domain, 1)?;
    runtime
        .domains
        .admit(Resource::Frames, domain, pages as u64)?;
    let entry = runtime
        .buffers
        .entries
        .iter()
        .position(Option::is_none)
        .ok_or(TASK_BUSY)?;
    let programs = &mut runtime.programs;
    let recycled = programs.allocator.recycled_frames();
    let mut frames = [const { None }; MAX_PAGES];
    let mapped = paging::allocate_zeroed(
        &mut programs.allocator,
        &mut programs.window,
        &mut frames[..pages],
    )
    .and_then(|()| {
        let addresses = frames
            .each_ref()
            .map(|frame| frame.as_ref().map_or(0, PhysicalFrame::start));
        runtime.tasks[owner]
            .as_mut()
            .expect("buffer owner must be live")
            .map_shared(&mut programs.window, &addresses[..pages], true)
    });
    let address = match mapped {
        Ok(address) => address,
        Err(status) => {
            // SAFETY: The frames were never mapped into any task.
            unsafe {
                paging::release_scrubbed(&mut programs.allocator, &mut programs.window, &mut frames)
            };
            runtime.expected_returned_frames += programs.allocator.recycled_frames() - recycled;
            return Err(status);
        }
    };
    let reused = recycled - programs.allocator.recycled_frames();
    // Every frame returns to the pool when the buffer is freed.
    runtime.expected_returned_frames += pages - reused;
    runtime.domains.charge(Resource::Buffers, domain, 1);
    runtime
        .domains
        .charge(Resource::Frames, domain, pages as u64);
    runtime.buffers.entries[entry] = Some(Buffer {
        owner,
        domain,
        address,
        frames,
        pages,
        grants: [None; TASK_COUNT],
    });
    Ok((
        address,
        Report::Create {
            address,
            pages,
            reused,
        },
    ))
}

fn grant(
    runtime: &mut Runtime,
    owner: usize,
    id: u64,
    address: u64,
    rights: u64,
) -> Result<(u64, Report), u64> {
    let writable = buffers::writable(rights).ok_or(TASK_BAD_ARGUMENT)?;
    let slot = children::live_slot(runtime, id).ok_or(TASK_NOT_FOUND)?;
    let buffer = runtime.buffers.owned(owner, address)?;
    if buffer.grants[slot].is_some() {
        return Err(TASK_BUSY);
    }
    // The grantee's domain holds the grant.
    let domain = runtime.domains.domain_of(slot);
    runtime.domains.admit(Resource::Grants, domain, 1)?;
    let buffer = runtime.buffers.owned(owner, address)?;
    let frames = buffer.addresses();
    let programs = &mut runtime.programs;
    let mapped = runtime.tasks[slot]
        .as_mut()
        .expect("live child has an address space")
        .map_shared(&mut programs.window, &frames[..buffer.pages], writable)?;
    buffer.grants[slot] = Some(Grant {
        id,
        address: mapped,
        writable,
        domain,
    });
    runtime.domains.charge(Resource::Grants, domain, 1);
    Ok((
        mapped,
        Report::Grant {
            id,
            address: mapped,
            writable,
        },
    ))
}

fn revoke(
    runtime: &mut Runtime,
    owner: usize,
    id: u64,
    address: u64,
) -> Result<(u64, Report), u64> {
    let slot = children::live_slot(runtime, id).ok_or(TASK_NOT_FOUND)?;
    let buffer = runtime.buffers.owned(owner, address)?;
    let grant = buffer.grants[slot].ok_or(TASK_NOT_FOUND)?;
    unmap(
        &mut runtime.tasks,
        &mut runtime.programs.window,
        buffer,
        slot,
        grant,
    );
    buffer.grants[slot] = None;
    runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
    Ok((
        0,
        Report::Revoke {
            id,
            address: grant.address,
        },
    ))
}

fn destroy(runtime: &mut Runtime, owner: usize, address: u64) -> Result<(u64, Report), u64> {
    let entry = runtime
        .buffers
        .entries
        .iter()
        .position(|buffer| {
            buffer
                .as_ref()
                .is_some_and(|buffer| buffer.owner == owner && buffer.address == address)
        })
        .ok_or(TASK_NOT_FOUND)?;
    let (frames, revoked) = free(runtime, entry, true);
    Ok((
        0,
        Report::Destroy {
            address,
            frames,
            revoked,
        },
    ))
}

/// Revoke every grant of a buffer, unmap it from its owner unless the owner
/// already retired, and return its frames. Return the frames freed and the
/// grants revoked.
fn free(runtime: &mut Runtime, entry: usize, owner_live: bool) -> (usize, usize) {
    let mut buffer = runtime.buffers.entries[entry]
        .take()
        .expect("freed buffer exists");
    let mut revoked = 0;
    for slot in 0..TASK_COUNT {
        if let Some(grant) = buffer.grants[slot].take() {
            unmap(
                &mut runtime.tasks,
                &mut runtime.programs.window,
                &buffer,
                slot,
                grant,
            );
            runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
            revoked += 1;
        }
    }
    if owner_live {
        let owner = Grant {
            id: 0,
            address: buffer.address,
            writable: true,
            domain: buffer.domain,
        };
        unmap(
            &mut runtime.tasks,
            &mut runtime.programs.window,
            &buffer,
            buffer.owner,
            owner,
        );
    }
    let mut addresses = [None; paging::MAX_TASK_FRAMES];
    for (address, frame) in addresses.iter_mut().zip(&buffer.frames) {
        *address = frame.as_ref().map(PhysicalFrame::start);
    }
    let programs = &mut runtime.programs;
    // SAFETY: Every mapping was removed above or retired with its task. The
    // BSP runs these operations under the bootstrap root and reloads a user
    // root before that task runs again, so no stale translation survives.
    unsafe {
        paging::release_scrubbed(
            &mut programs.allocator,
            &mut programs.window,
            &mut buffer.frames,
        );
    }
    runtime
        .domains
        .uncharge(Resource::Frames, buffer.domain, buffer.pages as u64);
    runtime
        .domains
        .uncharge(Resource::Buffers, buffer.domain, 1);
    if cfg!(feature = "smoke") {
        super::verify_recycled(runtime, addresses);
    }
    (buffer.pages, revoked)
}

/// The buffer frames charged to the domain slots that `inside` accepts.
pub(super) fn charged_pages(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .entries
        .iter()
        .flatten()
        .filter(|buffer| inside(buffer.domain))
        .map(|buffer| buffer.pages as u64)
        .sum()
}

/// The buffers charged to the domain slots that `inside` accepts.
pub(super) fn charged_buffers(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .entries
        .iter()
        .flatten()
        .filter(|buffer| inside(buffer.domain))
        .count() as u64
}

/// The grants charged to the domain slots that `inside` accepts.
pub(super) fn charged_grants(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .entries
        .iter()
        .flatten()
        .flat_map(|buffer| buffer.grants.iter().flatten())
        .filter(|grant| inside(grant.domain))
        .count() as u64
}

fn unmap(
    tasks: &mut [Option<paging::TaskAddressSpace>; TASK_COUNT],
    window: &mut paging::FrameWindow,
    buffer: &Buffer,
    slot: usize,
    grant: Grant,
) {
    let frames = buffer.addresses();
    tasks[slot]
        .as_mut()
        .expect("a mapped task is live")
        .unmap_shared(
            window,
            grant.address,
            &frames[..buffer.pages],
            grant.writable,
        )
        .expect("shared mapping matches its grant");
}

/// Return a grantee's mapping number `index`: its address and its detail.
pub(super) fn query(slot: usize, index: u64) -> Result<(u64, u64), u64> {
    with_runtime_mut(|runtime| {
        if !runtime.program.shares_buffers() {
            return Err(TASK_DENIED);
        }
        let index = usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?;
        runtime
            .buffers
            .entries
            .iter()
            .flatten()
            .filter_map(|buffer| Some((buffer.pages, buffer.grants[slot]?)))
            .nth(index)
            .map(|(pages, grant)| (grant.address, buffers::detail(pages, grant.writable)))
            .ok_or(TASK_NOT_FOUND)
    })
}

/// Drop the buffers and grants of a task that just retired. Its own page
/// tables are already scrubbed, so only other tasks' mappings are removed.
pub(super) fn retire(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    for entry in 0..CAPACITY {
        let Some(buffer) = runtime.buffers.entries[entry].as_mut() else {
            continue;
        };
        if buffer.owner == slot {
            let address = buffer.address;
            let (frames, revoked) = free(runtime, entry, false);
            Report::Destroy {
                address,
                frames,
                revoked,
            }
            .write(serial);
        } else if let Some(grant) = buffer.grants[slot].take() {
            runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
            writeln!(
                serial,
                "Buffer release: id={} address=0x{:x}",
                grant.id, grant.address
            )
            .unwrap();
        }
    }
}
