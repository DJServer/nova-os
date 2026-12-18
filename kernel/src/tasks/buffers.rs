//! Revocable shared buffers between a supervisor and its children.
//!
//! The supervisor owns each buffer and maps it read-write. A grant maps the
//! same frames into one child, read-only or read-write. Revocation, buffer
//! destruction and task retirement remove the mappings, and the frames are
//! scrubbed and returned only after no page table maps them. See ADR 0083.
//!
//! Each buffer's record, with its grants, lives in its own page of kernel
//! object memory, charged to the creator's domain as one frame beside the
//! buffer's pages (ADR 0101). The BSP owns the records as part of the
//! runtime and changes them only in task gates with interrupts masked.

use core::{fmt::Write, ptr};
use nova_abi::{
    PhysicalFrame,
    buffers::{self, MAX_PAGES},
    domains::Resource,
    user::{TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_NOT_FOUND},
};
use nova_hal::{Serial, x86};

use super::{Programs, Runtime, children, domains, slots::Tasks, with_bootstrap, with_runtime_mut};
use crate::paging;

/// The buffers of the running program. An entry is filled from
/// [`Buffers::put`] to [`Buffers::take`], and a filled entry's object page is
/// mapped and holds its record.
pub(super) struct Buffers {
    filled: super::objects::Index,
}

/// A buffer's page of kernel object memory: the frame that backs it, owned
/// by the page itself, and the record.
struct Page {
    frame: PhysicalFrame,
    buffer: Buffer,
}

const _: () = assert!(size_of::<Page>() <= super::objects::RECORD_BYTES);

fn object_page(entry: usize) -> usize {
    crate::paging::object_layout()
        .buffer_page(entry)
        .expect("a buffer entry has an object page")
}

fn page(entry: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging::object_address(object_page(entry)) as usize)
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
    /// The live grants, each naming its grantee's task slot. A slot holds
    /// at most one grant of a buffer.
    grants: Grants<Grant>,
}

use super::grants::{Grantee, Grants};
impl Grantee for Grant {
    fn slot(&self) -> usize {
        self.slot
    }
}

#[derive(Clone, Copy)]
struct Grant {
    /// The grantee's task slot.
    slot: usize,
    id: u64,
    address: u64,
    writable: bool,
    /// The domain slot charged for the grant: the grantee's domain when it
    /// was granted (ADR 0097).
    domain: usize,
}

impl Buffer {
    fn grant_of(&self, slot: usize) -> Option<Grant> {
        self.grants.get(slot).copied()
    }
    fn addresses(&self) -> [u64; MAX_PAGES] {
        self.frames
            .each_ref()
            .map(|frame| frame.as_ref().map_or(0, PhysicalFrame::start))
    }
}

impl Buffers {
    pub(super) const fn new() -> Self {
        Self {
            filled: super::objects::Index::new(object_page, nova_abi::objects::Layout::buffers),
        }
    }

    fn get(&self, entry: usize) -> Option<&Buffer> {
        self.filled.contains(entry).then(|| {
            // SAFETY: A filled entry's page is mapped and holds an initialized
            // record that only this table, owned by the BSP runtime, reaches.
            unsafe { &(*page(entry)).buffer }
        })
    }

    fn get_mut(&mut self, entry: usize) -> Option<&mut Buffer> {
        self.filled.contains(entry).then(|| {
            // SAFETY: As in `get`, and `&mut self` makes this access unique.
            unsafe { &mut (*page(entry)).buffer }
        })
    }

    fn iter(&self) -> impl Iterator<Item = &Buffer> + '_ {
        self.filled.iter().filter_map(|entry| self.get(entry))
    }

    /// The entry of the buffer that `owner` maps at `address`.
    fn find(&self, owner: usize, address: u64) -> Result<usize, u64> {
        self.filled
            .iter()
            .find(|&entry| {
                self.get(entry)
                    .is_some_and(|buffer| buffer.owner == owner && buffer.address == address)
            })
            .ok_or(TASK_NOT_FOUND)
    }

    fn owned(&mut self, owner: usize, address: u64) -> Result<&mut Buffer, u64> {
        let entry = self.find(owner, address)?;
        Ok(self.get_mut(entry).expect("a found buffer is filled"))
    }

    /// Allocate and map the object page of a free entry. Return the entry
    /// and how many recycled frames the page reused.
    fn reserve(&self, programs: &mut Programs) -> Result<(usize, usize), u64> {
        let entry = self.filled.first_empty(0).ok_or(TASK_BUSY)?;
        let (frame, reused) = super::objects::map(programs, object_page(entry))?;
        // SAFETY: The page was just mapped for this empty entry, and keeps its
        // frame until `release` takes it back.
        unsafe { ptr::addr_of_mut!((*page(entry)).frame).write(frame) };
        Ok((entry, reused))
    }

    /// Store `buffer` in reserved entry `entry`.
    fn put(&mut self, entry: usize, buffer: Buffer) {
        assert!(
            paging::object_mapped(object_page(entry)),
            "a buffer needs its page"
        );
        // SAFETY: The runtime just mapped this record. Page excludes the
        // index tail and removal precedes unmap under the same lock.
        let inserted = unsafe { self.filled.fill(entry) };
        assert!(inserted, "buffer entry already filled");
        // SAFETY: The page was mapped for this empty entry; Buffer has no drop.
        unsafe { ptr::addr_of_mut!((*page(entry)).buffer).write(buffer) };
    }

    /// Empty entry `entry` and return its record. Its page stays mapped until
    /// [`release`].
    fn take(&mut self, entry: usize) -> Buffer {
        assert!(self.filled.empty(entry), "buffer entry is empty");
        // SAFETY: The emptied entry's mapped page holds its record, which is
        // copied out before the page is unmapped.
        unsafe { ptr::addr_of!((*page(entry)).buffer).read() }
    }
}

/// Unmap the object page of entry `entry`, which is reserved or was just
/// taken, and return its frame scrubbed.
fn release(programs: &mut Programs, entry: usize) {
    // SAFETY: The page holds the frame `reserve` stored, and nothing refers
    // into it once its record is taken or before it is put.
    unsafe {
        let frame = ptr::addr_of!((*page(entry)).frame).read();
        super::objects::unmap(programs, object_page(entry), frame);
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
    let (first, second) = context.arguments();
    let result = with_bootstrap(caller_root, |runtime| {
        if !runtime
            .authority(caller)
            .contains(super::authority::Authority::BUFFERS)
        {
            return Err(TASK_DENIED);
        }
        match operation {
            nova_abi::user::TASK_BUFFER_CREATE => create(runtime, caller, first),
            nova_abi::user::TASK_BUFFER_GRANT => {
                grant(runtime, caller, first, second, context.value())
            }
            nova_abi::user::TASK_BUFFER_REVOKE => revoke(runtime, caller, first, second),
            nova_abi::user::TASK_BUFFER_DESTROY => destroy(runtime, caller, first),
            _ => unreachable!(),
        }
    });
    let (value, report) = result?;
    report.write(serial);
    Ok(value)
}

/// What a successful operation reports on the serial console.
enum Report {
    Release {
        id: u64,
        address: u64,
    },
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
            Self::Release { id, address } => {
                writeln!(serial, "Buffer release: id={id} address=0x{address:x}")
            }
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
    // The creator's domain pays for the buffer and its record page however
    // many tasks map it, so it must admit a buffer and the frames first.
    let domain = domains::domain_of(&runtime.tasks, owner);
    runtime.domains.admit(Resource::Buffers, domain, 1)?;
    runtime
        .domains
        .admit(Resource::Frames, domain, pages as u64 + 1)?;
    if runtime.buffers.filled.first_empty(0).is_none() {
        return Err(TASK_BUSY);
    }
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
        runtime
            .tasks
            .space_mut(owner)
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
    // The record page comes after the buffer's own frames, so that they
    // reuse recycled frames first.
    let (entry, record_reused) = match runtime.buffers.reserve(programs) {
        Ok(reserved) => reserved,
        Err(status) => {
            let addresses = frames
                .each_ref()
                .map(|frame| frame.as_ref().map_or(0, PhysicalFrame::start));
            runtime
                .tasks
                .space_mut(owner)
                .expect("buffer owner must be live")
                .unmap_shared(&mut programs.window, address, &addresses[..pages], true)
                .expect("a new mapping can be removed");
            // SAFETY: The owner's mapping was just removed, and the BSP reloads
            // a user root before the owner runs again.
            unsafe {
                paging::release_scrubbed(&mut programs.allocator, &mut programs.window, &mut frames)
            };
            runtime.expected_returned_frames += programs.allocator.recycled_frames() - recycled;
            return Err(status);
        }
    };
    // Every frame returns to the pool when the buffer is freed.
    runtime.expected_returned_frames += pages + 1 - reused - record_reused;
    runtime.domains.charge(Resource::Buffers, domain, 1);
    runtime
        .domains
        .charge(Resource::Frames, domain, pages as u64 + 1);
    runtime.buffers.put(
        entry,
        Buffer {
            owner,
            domain,
            address,
            frames,
            pages,
            // SAFETY: This entry is reserved under the runtime lock. Its previous
            // owner drained all leaves before releasing the record.
            grants: unsafe { Grants::new(object_page(entry), domain) },
        },
    );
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
    // A slot holds one grant of a buffer.
    if buffer.grant_of(slot).is_some() {
        return Err(TASK_BUSY);
    }
    // The grantee's domain holds the grant.
    let domain = domains::domain_of(&runtime.tasks, slot);
    runtime.domains.admit(Resource::Grants, domain, 1)?;
    let buffer = runtime.buffers.owned(owner, address)?;
    let frames = buffer.addresses();
    let programs = &mut runtime.programs;
    let mapped = runtime
        .tasks
        .space_mut(slot)
        .expect("live child has an address space")
        .map_shared(&mut programs.window, &frames[..buffer.pages], writable)?;
    let grant = Grant {
        slot,
        id,
        address: mapped,
        writable,
        domain,
    };
    if let Err(status) = buffer.grants.insert(
        grant,
        programs,
        &mut runtime.domains,
        &mut runtime.expected_returned_frames,
    ) {
        unmap(&mut runtime.tasks, &mut programs.window, buffer, grant);
        return Err(status);
    }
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
    let grant = buffer
        .grants
        .remove(slot, &mut runtime.programs, &mut runtime.domains)
        .ok_or(TASK_NOT_FOUND)?;
    unmap(
        &mut runtime.tasks,
        &mut runtime.programs.window,
        buffer,
        grant,
    );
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
    let entry = runtime.buffers.find(owner, address)?;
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
/// already retired, and return its frames and then its record page. Return
/// the buffer's own frames freed and the grants revoked.
fn free(runtime: &mut Runtime, entry: usize, owner_live: bool) -> (usize, usize) {
    let mut buffer = runtime.buffers.take(entry);
    let mut revoked = 0;
    while let Some(grant) = buffer
        .grants
        .pop(&mut runtime.programs, &mut runtime.domains)
    {
        unmap(
            &mut runtime.tasks,
            &mut runtime.programs.window,
            &buffer,
            grant,
        );
        runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
        revoked += 1;
    }
    if owner_live {
        let owner = Grant {
            slot: buffer.owner,
            id: 0,
            address: buffer.address,
            writable: true,
            domain: buffer.domain,
        };
        unmap(
            &mut runtime.tasks,
            &mut runtime.programs.window,
            &buffer,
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
        .uncharge(Resource::Frames, buffer.domain, buffer.pages as u64 + 1);
    runtime
        .domains
        .uncharge(Resource::Buffers, buffer.domain, 1);
    if cfg!(feature = "smoke") {
        super::verify_recycled(runtime, addresses);
    }
    release(&mut runtime.programs, entry);
    (buffer.pages, revoked)
}

/// The buffer frames, record pages included, charged to the domain slots
/// that `inside` accepts.
pub(super) fn charged_pages(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .iter()
        .filter(|buffer| inside(buffer.domain))
        .map(|buffer| buffer.pages as u64 + 1 + buffer.grants.pages())
        .sum()
}

/// The buffers charged to the domain slots that `inside` accepts.
pub(super) fn charged_buffers(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .iter()
        .filter(|buffer| inside(buffer.domain))
        .count() as u64
}

/// The grants charged to the domain slots that `inside` accepts.
pub(super) fn charged_grants(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .buffers
        .iter()
        .flat_map(|buffer| buffer.grants.iter())
        .filter(|grant| inside(grant.domain))
        .count() as u64
}

fn unmap(tasks: &mut Tasks, window: &mut paging::FrameWindow, buffer: &Buffer, grant: Grant) {
    let frames = buffer.addresses();
    tasks
        .space_mut(grant.slot)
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
        if !runtime
            .authority(slot)
            .contains(super::authority::Authority::BUFFERS)
        {
            return Err(TASK_DENIED);
        }
        let index = usize::try_from(index).map_err(|_| TASK_NOT_FOUND)?;
        runtime
            .buffers
            .iter()
            .filter_map(|buffer| Some((buffer.pages, buffer.grant_of(slot)?)))
            .nth(index)
            .map(|(pages, grant)| (grant.address, buffers::detail(pages, grant.writable)))
            .ok_or(TASK_NOT_FOUND)
    })
}

/// Each owned buffer and each incoming grant occupies at least one
/// page of the same user window. Record only values, never references
/// into freed records. The BSP drains this stack buffer after unlocking.
pub(super) struct Retirement {
    reports: [Option<Report>; buffers::WINDOW_PAGES],
    len: usize,
}

impl Retirement {
    pub(super) fn new() -> Self {
        Self {
            reports: [const { None }; buffers::WINDOW_PAGES],
            len: 0,
        }
    }

    pub(super) fn write(self, serial: &mut Serial) {
        for report in self.reports.into_iter().take(self.len).flatten() {
            report.write(serial);
        }
    }
}

/// Drop the buffers and grants of a task that just retired. Its own page
/// tables are already scrubbed, so only other tasks' mappings are removed.
pub(super) fn retire(
    runtime: &mut Runtime,
    serial: &mut Serial,
    slot: usize,
    mut reports: Option<&mut Retirement>,
) {
    let mut emit = |report: Report| {
        if let Some(batch) = &mut reports {
            batch.reports[batch.len] = Some(report);
            batch.len += 1;
        } else {
            report.write(serial);
        }
    };
    for group in runtime.buffers.filled.groups() {
        for entry in runtime.buffers.filled.group(group) {
            let Some(buffer) = runtime.buffers.get_mut(entry) else {
                continue;
            };
            if buffer.owner == slot {
                let address = buffer.address;
                let (frames, revoked) = free(runtime, entry, false);
                emit(Report::Destroy {
                    address,
                    frames,
                    revoked,
                });
            } else if let Some(grant) =
                buffer
                    .grants
                    .remove(slot, &mut runtime.programs, &mut runtime.domains)
            {
                runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
                emit(Report::Release {
                    id: grant.id,
                    address: grant.address,
                });
            }
        }
    }
}
