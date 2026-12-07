//! Resource domains of the running program (ADR 0094).
//!
//! The runtime owns one domain tree for the life of a boot-console program.
//! The program's first task belongs to the system domain, and every child
//! joins its spawner's domain unless it is spawned into another one. Each
//! task names domains only through its own capability slots. Every frame
//! of a task's address space and every shared-buffer frame is charged to one
//! domain (ADR 0095), and so is every task slot, created domain, buffer and
//! buffer grant (ADR 0097). Every new charge must fit the guarantees and
//! limits of its resource (ADR 0096).
//!
//! The root's and the system domain's records live in this state. Each
//! created domain's record lives in its own page of kernel object memory,
//! charged to its parent as one frame (ADR 0099). Each task of the domain
//! supervisor's program keeps its capability table in an object page too,
//! charged to the task's domain as one frame (ADR 0100). The BSP owns this state
//! and the object pages with the rest of the runtime and changes them only
//! in task gates with interrupts masked.

use core::{fmt::Write, ptr};

use nova_abi::{
    PhysicalFrame,
    domains::{
        Capabilities, Capability, CapabilityError, Domains, Error, Id, MAX_DOMAINS, QuotaError,
        RESOURCES, ROOT, Record, Resource, SYSTEM, Store, rights,
    },
    user::{
        TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_DOMAIN_CONFIGURE, TASK_DOMAIN_CREATE,
        TASK_DOMAIN_DESTROY, TASK_DOMAIN_MEMORY, TASK_DOMAIN_QUERY, TASK_DOMAIN_QUOTAS,
        TASK_DOMAIN_RELEASE, TASK_DOMAIN_SPAWN, TASK_NO_MEMORY, TASK_NOT_FOUND, TASK_OK,
        TASK_OVER_LIMIT, TASK_OVERCOMMIT,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Program, Programs, Runtime, TASK_COUNT, buffers, children, enter_bootstrap_root,
    switch_tracked_root, with_runtime, with_runtime_mut,
};
use crate::paging;

const _: () = assert!(MAX_DOMAINS <= paging::OBJECT_PAGES && MAX_DOMAINS.is_multiple_of(64));

/// A created domain's page of kernel object memory: the frame that backs
/// it, owned by the page itself, and the record.
struct Page {
    frame: PhysicalFrame,
    record: Record,
}

const _: () = assert!(size_of::<Page>() <= 4096);

fn page(index: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging::object_address(index) as usize)
}

/// The records of one tree: the permanent ones here, created ones in object
/// pages. A slot is filled from `put` to `take`, and a filled slot's object
/// page is mapped and holds its record. A page is mapped by
/// [`map_record_page`] before its slot is filled and unmapped by
/// [`unmap_record_page`] after it is emptied.
struct Records {
    permanent: [Option<Record>; 2],
    /// One bit per created slot that holds a record.
    filled: [u64; MAX_DOMAINS / 64],
}

impl Records {
    fn filled(&self, index: usize) -> bool {
        index < MAX_DOMAINS && self.filled[index / 64] & 1 << (index % 64) != 0
    }
}

impl Store for Records {
    fn get(&self, index: usize) -> Option<&Record> {
        if index <= SYSTEM {
            return self.permanent[index].as_ref();
        }
        self.filled(index).then(|| {
            // SAFETY: A filled slot's page is mapped and holds an initialized
            // record that only this tree, owned by the BSP runtime, reaches.
            unsafe { &(*page(index)).record }
        })
    }

    fn get_mut(&mut self, index: usize) -> Option<&mut Record> {
        if index <= SYSTEM {
            return self.permanent[index].as_mut();
        }
        self.filled(index).then(|| {
            // SAFETY: As in `get`, and `&mut self` makes this access unique.
            unsafe { &mut (*page(index)).record }
        })
    }

    fn put(&mut self, index: usize, record: Record) {
        if index <= SYSTEM {
            assert!(self.permanent[index].replace(record).is_none());
            return;
        }
        assert!(!self.filled(index), "slot already filled");
        assert!(paging::object_mapped(index), "a record needs its page");
        // SAFETY: The page was mapped for this empty slot; Record has no drop.
        unsafe { ptr::addr_of_mut!((*page(index)).record).write(record) };
        self.filled[index / 64] |= 1 << (index % 64);
    }

    fn take(&mut self, index: usize) -> Record {
        assert!(index > SYSTEM, "the permanent records stay");
        assert!(self.filled(index), "slot is empty");
        self.filled[index / 64] &= !(1 << (index % 64));
        // SAFETY: The filled slot's mapped page holds its record, which is
        // copied out before the page is unmapped.
        unsafe { ptr::addr_of!((*page(index)).record).read() }
    }
}

/// Allocate and map a zeroed frame as the object page of slot `index`.
/// Return how many recycled frames it reused.
fn map_record_page(programs: &mut Programs, index: usize) -> Result<usize, u64> {
    let recycled = programs.allocator.recycled_frames();
    let mut frames = [None];
    paging::allocate_zeroed(&mut programs.allocator, &mut programs.window, &mut frames)?;
    let frame = frames[0].take().expect("an allocated frame");
    // SAFETY: The BSP owns the unmapped slot and the new frame, which the
    // page keeps until `unmap_record_page` takes it back.
    unsafe {
        paging::map_object(index, frame.start());
        ptr::addr_of_mut!((*page(index)).frame).write(frame);
    }
    Ok(recycled - programs.allocator.recycled_frames())
}

/// Unmap slot `index`'s object page, whose record was taken, and return its
/// frame scrubbed.
fn unmap_record_page(programs: &mut Programs, index: usize) {
    // SAFETY: The page holds the frame `map_record_page` stored. Nothing
    // refers into the page once its record is taken, and the frame is
    // released only after the entry is cleared and flushed.
    let frame = unsafe {
        let frame = ptr::addr_of!((*page(index)).frame).read();
        let physical = paging::unmap_object(index);
        assert_eq!(physical, frame.start(), "an object page moved");
        frame
    };
    let mut frames = [Some(frame)];
    // SAFETY: The frame was mapped only as this object page, now unmapped.
    unsafe { paging::release_scrubbed(&mut programs.allocator, &mut programs.window, &mut frames) };
}

/// The object page of task slot `slot`'s capability table, after the
/// domain records.
const fn table_index(slot: usize) -> usize {
    MAX_DOMAINS + slot
}

const _: () = assert!(table_index(TASK_COUNT) <= paging::OBJECT_PAGES);
const _: () = assert!(size_of::<Capabilities>() <= 4096);

fn table(slot: usize) -> *mut Capabilities {
    ptr::with_exposed_provenance_mut(paging::object_address(table_index(slot)) as usize)
}

/// Allocate and map a capability table for task slot `slot` and fill it
/// with `capabilities`. Return the frame that backs it and how many
/// recycled frames it reused.
fn map_table(
    programs: &mut Programs,
    slot: usize,
    capabilities: Capabilities,
) -> Result<(PhysicalFrame, usize), u64> {
    let recycled = programs.allocator.recycled_frames();
    let mut frames = [None];
    paging::allocate_zeroed(&mut programs.allocator, &mut programs.window, &mut frames)?;
    let frame = frames[0].take().expect("an allocated frame");
    // SAFETY: The BSP owns the unmapped table page of this task slot and the
    // new frame, which the state keeps until `unmap_table` takes it back.
    unsafe {
        paging::map_object(table_index(slot), frame.start());
        table(slot).write(capabilities);
    }
    Ok((frame, recycled - programs.allocator.recycled_frames()))
}

/// Unmap task slot `slot`'s capability table and return `frame`, which
/// backs it, scrubbed.
fn unmap_table(programs: &mut Programs, slot: usize, frame: PhysicalFrame) {
    // SAFETY: No reference into the table outlives a domain operation, and
    // the frame is released only after the entry is cleared and flushed.
    let physical = unsafe { paging::unmap_object(table_index(slot)) };
    assert_eq!(physical, frame.start(), "a capability table moved");
    let mut frames = [Some(frame)];
    // SAFETY: The frame was mapped only as this table page, now unmapped.
    unsafe { paging::release_scrubbed(&mut programs.allocator, &mut programs.window, &mut frames) };
}

pub(super) struct State {
    tree: Domains<Records>,
    /// The domain slot of each live task.
    members: [Option<usize>; TASK_COUNT],
    /// The frame of each task's capability table, charged to its domain.
    /// Only the domain supervisor's program has tables.
    tables: [Option<PhysicalFrame>; TASK_COUNT],
    /// The frames of each live task's address space, all charged to its
    /// domain.
    task_frames: [u64; TASK_COUNT],
    /// The domain slot that the spawn in progress places its child in,
    /// instead of the spawner's.
    target: Option<usize>,
}

/// The frames the domain supervisor's tree may hold: a small machine, so
/// that the test can exhaust it (ADR 0096). Other programs' trees hold
/// every frame the allocator can supply.
const DOMAINS_CAPACITY: u64 = 48;

impl State {
    /// The tree of a new program, whose first tasks join the system domain
    /// with the frames of their address spaces, which the system domain is
    /// guaranteed with their task slots. The tree may hold those and the
    /// `available` frames of the allocator, every entry of the kernel tables
    /// the program uses and every domain slot. The domain supervisor also
    /// holds the root's capability.
    ///
    /// The supervisor's capability table is allocated here and charged to
    /// the system domain with its first frames. Return the state and the
    /// fresh frames the table took, which return to the pool at the end.
    pub(super) fn new(
        program: Program,
        frames: [Option<u64>; TASK_COUNT],
        programs: &mut Programs,
    ) -> (Self, usize) {
        let mut tables = [const { None }; TASK_COUNT];
        let mut fresh = 0;
        if program == Program::Domains {
            let (frame, reused) = map_table(programs, children::PARENT_SLOT, Capabilities::new())
                .expect("cannot allocate the supervisor's capability table");
            tables[children::PARENT_SLOT] = Some(frame);
            fresh = 1 - reused;
        }
        let table_frames = tables.iter().flatten().count() as u64;
        let available = programs.allocator.available_frames();
        let first = frames.iter().flatten().sum::<u64>() + table_frames;
        let mut capacity = first + available;
        if program == Program::Domains {
            capacity = capacity.min(DOMAINS_CAPACITY);
        }
        let tasks = (0..TASK_COUNT)
            .filter(|&slot| {
                frames[slot].is_some()
                    || program.manages_children() && children::is_child_slot(slot)
            })
            .count() as u64;
        let first_tasks = frames.iter().flatten().count() as u64;
        let (buffers, grants) = if program.shares_buffers() {
            let buffers = buffers::CAPACITY as u64;
            (buffers, buffers * children::CHILD_CAPACITY as u64)
        } else {
            (0, 0)
        };
        let mut capacities = [0; RESOURCES];
        let mut system = [0; RESOURCES];
        for (resource, (all, guaranteed)) in [
            (Resource::Frames, (capacity, first)),
            (Resource::Tasks, (tasks, first_tasks)),
            // The root and the system domain are permanent and charged to
            // nobody.
            (Resource::Domains, (MAX_DOMAINS as u64 - 2, 0)),
            (Resource::Buffers, (buffers, 0)),
            (Resource::Grants, (grants, 0)),
        ] {
            capacities[resource.index()] = all;
            system[resource.index()] = guaranteed;
        }
        let tree = Domains::new(
            Records {
                permanent: [None; 2],
                filled: [0; MAX_DOMAINS / 64],
            },
            capacities,
            system,
        );
        let mut state = Self {
            tree,
            members: [None; TASK_COUNT],
            tables,
            task_frames: [0; TASK_COUNT],
            target: None,
        };
        for (slot, frames) in frames.into_iter().enumerate() {
            if let Some(frames) = frames {
                state.place(slot, SYSTEM, frames);
            }
        }
        if program == Program::Domains {
            let root = state.tree.id(ROOT).expect("the root is permanent");
            let (table, tree) = state.capabilities_mut(children::PARENT_SLOT);
            table
                .insert(
                    tree,
                    Capability {
                        domain: root,
                        rights: rights::ALL,
                    },
                )
                .expect("an empty table has room");
        }
        (state, fresh)
    }

    /// Task slot `slot`'s capability table, which it must have.
    fn capabilities(&self, slot: usize) -> &Capabilities {
        assert!(
            self.tables[slot].is_some(),
            "the task has no capability table"
        );
        // SAFETY: A task's table page is mapped while `tables` holds its
        // frame and is reached only through this state.
        unsafe { &*table(slot) }
    }

    /// Task slot `slot`'s capability table for change, with the tree that
    /// checks it.
    fn capabilities_mut(&mut self, slot: usize) -> (&mut Capabilities, &Domains<Records>) {
        assert!(
            self.tables[slot].is_some(),
            "the task has no capability table"
        );
        // SAFETY: As in `capabilities`; `&mut self` makes the access unique,
        // and the page is not part of the tree.
        (unsafe { &mut *table(slot) }, &self.tree)
    }

    /// The frames task slot `slot` holds beside its address space.
    fn table_frames(&self, slot: usize) -> u64 {
        u64::from(self.tables[slot].is_some())
    }

    /// Record a new task of `frames` frames in domain slot `domain`, without
    /// changing its capabilities. Only a task slot and frames that a retired
    /// task of the same domain returned just before are placed without
    /// admission.
    pub(super) fn place(&mut self, slot: usize, domain: usize, frames: u64) {
        assert!(self.members[slot].is_none(), "task slot already placed");
        self.members[slot] = Some(domain);
        self.task_frames[slot] = frames;
        self.charge(Resource::Tasks, domain, 1);
        self.charge(Resource::Frames, domain, frames + self.table_frames(slot));
    }

    /// The units in use and the unused guarantees of `resource` fit in its
    /// capacity.
    fn assert_fits(&self, resource: Resource) {
        assert!(
            self.tree.fits(resource, ROOT, 0),
            "domain charges overran the guarantees"
        );
    }

    /// Whether domain slot `domain` may be charged `units` more units of
    /// `resource`.
    pub(super) fn admit(&self, resource: Resource, domain: usize, units: u64) -> Result<(), u64> {
        self.tree
            .admit(resource, domain, units)
            .map_err(|error| quota_status(resource, error))
    }

    /// Move a placed task to `domain` with its charges, and give it a member
    /// capability for that domain in its slot 0.
    fn join(&mut self, slot: usize, domain: Id) {
        assert!(self.tree.is_live(domain));
        let old = self.members[slot].expect("a joining task is placed");
        let frames = self.task_frames[slot] + self.table_frames(slot);
        self.uncharge(Resource::Tasks, old, 1);
        self.uncharge(Resource::Frames, old, frames);
        self.charge(Resource::Tasks, domain.index(), 1);
        self.charge(Resource::Frames, domain.index(), frames);
        self.members[slot] = Some(domain.index());
        if self.tables[slot].is_some() {
            let (table, tree) = self.capabilities_mut(slot);
            *table = Capabilities::new();
            table
                .insert(
                    tree,
                    Capability {
                        domain,
                        rights: rights::MEMBER,
                    },
                )
                .expect("an empty table has room");
        }
    }

    /// Admit and place a new task of `frames` frames in the target domain
    /// of a domain spawn, or else in the domain of task `spawner`, with a
    /// member capability for it. The domain must admit a task slot and the
    /// frames.
    ///
    /// A child of a task with a capability table gets its own table, one
    /// more frame for the domain (ADR 0100). Return the frames the table
    /// takes, which return to the pool when the task retires.
    pub(super) fn admit_task(
        &mut self,
        programs: &mut Programs,
        slot: usize,
        spawner: usize,
        frames: u64,
    ) -> Result<usize, u64> {
        let domain = self
            .target
            .take()
            .unwrap_or_else(|| self.members[spawner].expect("a live spawner has a domain"));
        let table = self.tables[spawner].is_some();
        self.admit(Resource::Tasks, domain, 1)?;
        self.admit(Resource::Frames, domain, frames + u64::from(table))?;
        let mut taken = 0;
        if table {
            assert!(self.tables[slot].is_none(), "task slot already has a table");
            let (frame, _) = map_table(programs, slot, Capabilities::new())?;
            self.tables[slot] = Some(frame);
            taken = 1;
        }
        self.place(slot, domain, frames);
        let id = self.tree.id(domain).expect("a member's domain is live");
        self.join(slot, id);
        Ok(taken)
    }

    /// The domain slot that task `slot` belongs to.
    pub(super) fn domain_of(&self, slot: usize) -> usize {
        self.members[slot].expect("a live task has a domain")
    }

    /// Charge frames that task `slot` added to its address space.
    pub(super) fn grow(&mut self, slot: usize, frames: u64) {
        self.task_frames[slot] += frames;
        self.charge(Resource::Frames, self.domain_of(slot), frames);
    }

    /// Return frames that task `slot` removed from its address space.
    pub(super) fn shrink(&mut self, slot: usize, frames: u64) {
        self.task_frames[slot] = self.task_frames[slot]
            .checked_sub(frames)
            .expect("a task returned more frames than it held");
        self.uncharge(Resource::Frames, self.domain_of(slot), frames);
    }

    /// Charge or return units of `resource` that domain slot `domain` holds
    /// outside the task's own charges, such as buffers and grants. Every
    /// charge must have been admitted, or return what was just returned.
    pub(super) fn charge(&mut self, resource: Resource, domain: usize, units: u64) {
        self.tree.charge(resource, domain, units);
        self.assert_fits(resource);
    }

    pub(super) fn uncharge(&mut self, resource: Resource, domain: usize, units: u64) {
        self.tree.uncharge(resource, domain, units);
    }

    /// Forget a retired task whose address space returned `reclaimed`
    /// frames, which must be exactly what its domain was charged for it.
    /// Its capability table is uncharged with it, and returns at
    /// [`State::release_table`].
    pub(super) fn retire(&mut self, slot: usize, reclaimed: u64) {
        let domain = self.domain_of(slot);
        assert_eq!(
            self.task_frames[slot], reclaimed,
            "a task's charge must match the frames it returned"
        );
        self.uncharge(
            Resource::Frames,
            domain,
            reclaimed + self.table_frames(slot),
        );
        self.uncharge(Resource::Tasks, domain, 1);
        self.task_frames[slot] = 0;
        self.members[slot] = None;
    }

    /// Return the capability table of retired task slot `slot`, after its
    /// address space, so that its frames return in the order the smoke check
    /// expects.
    pub(super) fn release_table(&mut self, programs: &mut Programs, slot: usize) {
        assert!(self.members[slot].is_none(), "the task is still placed");
        if let Some(frame) = self.tables[slot].take() {
            unmap_table(programs, slot, frame);
        }
    }

    /// Free the records below the destroyed domain in slot `top`, leaves
    /// first, returning each one's domain entry and page to its parent. Every
    /// other charge of the removed domains must already be returned.
    fn free_removed(&mut self, programs: &mut Programs, top: usize) {
        loop {
            let leaf = self.tree.removed_leaf(top);
            let parent = self
                .tree
                .parent_index(leaf)
                .expect("a removed domain has a parent");
            self.uncharge(Resource::Domains, parent, 1);
            self.uncharge(Resource::Frames, parent, 1);
            self.tree.free(leaf);
            unmap_record_page(programs, leaf);
            if leaf == top {
                return;
            }
        }
    }

    /// Destroy the domains a finished program left, whose tasks have all
    /// retired, and check that nothing stays charged.
    pub(super) fn finish(&mut self, programs: &mut Programs) {
        for parent in [ROOT, SYSTEM] {
            while let Some(child) = self.tree.children(parent).find(|&child| child != SYSTEM) {
                let id = self.tree.id(child).expect("a child is live");
                self.tree
                    .destroy(id)
                    .expect("a created domain can be destroyed");
                self.free_removed(programs, child);
            }
        }
        for resource in Resource::ALL {
            assert_eq!(
                self.tree.used(resource),
                0,
                "a finished program left {} charged",
                resource.name()
            );
        }
        assert_eq!(self.tree.live(), 2, "only the permanent domains remain");
    }

    fn tasks_within(&self, top: usize) -> u64 {
        self.members
            .iter()
            .flatten()
            .filter(|&&domain| self.tree.within(domain, top))
            .count() as u64
    }

    /// The domains below slot `top`, each charged to its parent: every
    /// domain of its subtree but `top`, the root and the system domain.
    fn created_below(&self, top: usize) -> u64 {
        let mut count = 0;
        self.tree.walk(top, |index| {
            if index != top && index > SYSTEM {
                count += 1;
            }
        });
        count
    }
}

/// The units of `resource` that live domain slot `top` and its subtree
/// hold, counted from the address spaces, tables, buffers and records
/// themselves.
fn held(runtime: &Runtime, resource: Resource, top: usize) -> u64 {
    let state = &runtime.domains;
    let inside = |domain: usize| state.tree.within(domain, top);
    match resource {
        Resource::Frames => {
            let tasks: u64 = (0..TASK_COUNT)
                .filter(|&slot| state.members[slot].is_some_and(inside))
                .filter_map(|slot| runtime.tasks[slot].as_ref())
                .map(|task| task.allocated_frames() as u64)
                .sum();
            let tables: u64 = (0..TASK_COUNT)
                .filter(|&slot| state.members[slot].is_some_and(inside))
                .map(|slot| state.table_frames(slot))
                .sum();
            // Each domain below `top` has a record page charged to its
            // parent.
            tasks + tables + buffers::charged_pages(runtime, inside) + state.created_below(top)
        }
        Resource::Tasks => (0..TASK_COUNT)
            .filter(|&slot| {
                runtime.tasks[slot].is_some() && state.members[slot].is_some_and(inside)
            })
            .count() as u64,
        Resource::Domains => state.created_below(top),
        Resource::Buffers => buffers::charged_buffers(runtime, inside),
        Resource::Grants => buffers::charged_grants(runtime, inside),
    }
}

fn live_tasks(runtime: &Runtime) -> [bool; TASK_COUNT] {
    core::array::from_fn(|slot| runtime.tasks[slot].is_some())
}

fn status(error: CapabilityError) -> u64 {
    match error {
        CapabilityError::NotFound => TASK_NOT_FOUND,
        CapabilityError::Denied => TASK_DENIED,
        CapabilityError::Full => TASK_BUSY,
    }
}

/// Serve a domain operation for task `index` of the running program. Return
/// false for any other operation.
pub(super) fn control(context: &mut x86::UserContext, index: usize, caller_root: u64) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_DOMAIN_CREATE
            | TASK_DOMAIN_DESTROY
            | TASK_DOMAIN_SPAWN
            | TASK_DOMAIN_QUERY
            | TASK_DOMAIN_MEMORY
            | TASK_DOMAIN_CONFIGURE
            | TASK_DOMAIN_QUOTAS
            | TASK_DOMAIN_RELEASE
    ) {
        return false;
    }
    // SAFETY: The BSP is in a user interrupt gate with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    let (slot, argument) = context.arguments();
    let length = context.value();
    let result = if with_runtime(|runtime| runtime.program) != Program::Domains {
        Err(TASK_DENIED)
    } else {
        match operation {
            TASK_DOMAIN_CREATE => create(&mut serial, index, slot, caller_root),
            TASK_DOMAIN_DESTROY => destroy(&mut serial, index, slot, caller_root),
            TASK_DOMAIN_SPAWN => spawn(&mut serial, index, slot, argument, length, caller_root),
            TASK_DOMAIN_QUERY => query(index, slot),
            TASK_DOMAIN_RELEASE => release(index, slot),
            _ => match Resource::decode(slot) {
                None => Err(TASK_BAD_ARGUMENT),
                Some((resource, slot)) => match operation {
                    TASK_DOMAIN_MEMORY => usage(index, resource, slot),
                    TASK_DOMAIN_CONFIGURE => {
                        configure(&mut serial, index, resource, slot, argument, length)
                    }
                    _ => quotas(index, resource, slot),
                },
            },
        }
    };
    let (status, value, detail) = match result {
        Ok((value, detail)) => (TASK_OK, value, detail),
        Err(status) => (status, 0, 0),
    };
    context.set_status(status);
    context.set_value(value);
    context.set_auxiliary_value(detail);
    true
}

/// Create a child of the domain in `slot`. The parent is charged one domain
/// and the frame of the new domain's record page (ADR 0097, ADR 0099).
fn create(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    // The record page is zeroed through the frame window.
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let parent = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CREATE)
            .map_err(status)?
            .domain;
        state.admit(Resource::Domains, parent.index(), 1)?;
        state.admit(Resource::Frames, parent.index(), 1)?;
        let new = state.tree.free_index().ok_or(TASK_BUSY)?;
        let reused = map_record_page(&mut runtime.programs, new)?;
        // The page returns to the pool when the domain is freed.
        runtime.expected_returned_frames += 1 - reused;
        let state = &mut runtime.domains;
        let id = match state.tree.create(parent, new) {
            Ok(id) => id,
            Err(error) => {
                unmap_record_page(&mut runtime.programs, new);
                return Err(match error {
                    Error::Stale => TASK_NOT_FOUND,
                    Error::Full | Error::Depth | Error::Permanent => TASK_BUSY,
                });
            }
        };
        let (table, tree) = state.capabilities_mut(index);
        let inserted = table.insert(
            tree,
            Capability {
                domain: id,
                rights: rights::ALL,
            },
        );
        match inserted {
            Ok(new_slot) => {
                state.charge(Resource::Domains, parent.index(), 1);
                state.charge(Resource::Frames, parent.index(), 1);
                Ok((new_slot, id, parent))
            }
            Err(error) => {
                // Without a slot for its capability the domain could never be
                // reached again.
                state
                    .tree
                    .destroy(id)
                    .expect("a new domain can be destroyed");
                state.tree.free(new);
                unmap_record_page(&mut runtime.programs, new);
                Err(status(error))
            }
        }
    });
    switch_tracked_root(caller_root);
    let (new_slot, id, parent) = result?;
    writeln!(
        serial,
        "Domain create: id={} parent={} task={}",
        id.index(),
        parent.index(),
        index + 1
    )
    .unwrap();
    Ok((new_slot as u64, id.index() as u64))
}

fn query(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let capability = state
            .capabilities(index)
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let top = capability.domain.index();
        Ok((
            state.tasks_within(top),
            u64::from(capability.rights) | (state.tree.subtree_len(top) as u64) << 8,
        ))
    })
}

/// Empty the caller's capability slot. The domain stays.
fn release(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        state
            .capabilities(index)
            .check(&state.tree, slot, 0)
            .map_err(status)?;
        state.capabilities_mut(index).0.remove(slot);
        Ok((0, 0))
    })
}

/// The units of `resource` charged to the domain in `slot` with its
/// subtree, and to the domain itself. The tree must match what the subtree
/// actually holds.
fn usage(index: usize, resource: Resource, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let capability = state
            .capabilities(index)
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let top = capability.domain.index();
        let charged = state.tree.total(resource, top);
        assert_eq!(
            charged,
            held(runtime, resource, top),
            "the domain charges must match the {} held",
            resource.name()
        );
        Ok((charged, state.tree.own(resource, top)))
    })
}

fn spawn(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    address: u64,
    length: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    // Only the program's first task manages children.
    if index != children::PARENT_SLOT {
        return Err(TASK_DENIED);
    }
    let domain = with_runtime(|runtime| {
        let state = &runtime.domains;
        state
            .capabilities(index)
            .check(&state.tree, slot, rights::SPAWN)
            .map(|capability| capability.domain)
            .map_err(status)
    })?;
    // The child is admitted and placed in the target domain as soon as its
    // address space is built.
    with_runtime_mut(|runtime| runtime.domains.target = Some(domain.index()));
    let spawned = children::spawn_arguments(serial, caller_root, address, length);
    with_runtime_mut(|runtime| runtime.domains.target = None);
    let id = spawned?;
    writeln!(serial, "Domain spawn: task={id} domain={}", domain.index()).unwrap();
    Ok((id, 0))
}

fn destroy(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    let (id, removed, victims, frames) = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let capability = state
            .capabilities(index)
            .check(&state.tree, slot, rights::DESTROY)
            .map_err(status)?;
        let top = capability.domain.index();
        // A task cannot destroy the domain it runs in.
        if state.members[index].is_some_and(|domain| state.tree.within(domain, top)) {
            return Err(TASK_DENIED);
        }
        let frames = state.tree.total(Resource::Frames, top);
        let removed = match state.tree.destroy(capability.domain) {
            Ok(removed) => removed,
            Err(Error::Permanent) => return Err(TASK_DENIED),
            Err(Error::Stale | Error::Full | Error::Depth) => return Err(TASK_NOT_FOUND),
        };
        state.capabilities_mut(index).0.remove(slot);
        let live = live_tasks(runtime);
        let state = &runtime.domains;
        let victims: [bool; TASK_COUNT] = core::array::from_fn(|task| {
            live[task] && state.members[task].is_some_and(|domain| state.tree.removed(domain))
        });
        Ok((capability.domain, removed, victims, frames))
    })?;
    let mut cancelled = 0;
    for (task, _) in victims.iter().enumerate().filter(|(_, victim)| **victim) {
        children::cancel(serial, task);
        cancelled += 1;
    }
    // Teardown returned every task's charges; the records go last, and
    // their pages are scrubbed through the frame window.
    enter_bootstrap_root();
    with_runtime_mut(|runtime| {
        runtime
            .domains
            .free_removed(&mut runtime.programs, id.index());
    });
    switch_tracked_root(caller_root);
    writeln!(
        serial,
        "Domain destroy: id={} domains={removed} tasks={cancelled} frames={frames}",
        id.index()
    )
    .unwrap();
    Ok((cancelled, removed as u64))
}

/// The status for a refused request or setting: memory that is not free
/// outside other domains' guarantees is TASK_NO_MEMORY, and a kernel table
/// entry TASK_BUSY, as when the table is full.
fn quota_status(resource: Resource, error: QuotaError) -> u64 {
    match error {
        QuotaError::Invalid => TASK_BAD_ARGUMENT,
        QuotaError::Limit => TASK_OVER_LIMIT,
        QuotaError::Unavailable if resource == Resource::Frames => TASK_NO_MEMORY,
        QuotaError::Unavailable => TASK_BUSY,
        QuotaError::Overcommit => TASK_OVERCOMMIT,
    }
}

/// Set the guarantee and limit of `resource` for the domain in `slot`. A
/// task cannot configure the root, the system domain or a domain it runs
/// in.
fn configure(
    serial: &mut Serial,
    index: usize,
    resource: Resource,
    slot: u64,
    guarantee: u64,
    limit: u64,
) -> Result<(u64, u64), u64> {
    let domain = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        let caller = state.domain_of(index);
        if matches!(domain, ROOT | SYSTEM) || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        state
            .tree
            .configure(resource, domain, guarantee, limit)
            .map_err(|error| quota_status(resource, error))?;
        Ok(domain)
    });
    let name = resource.name();
    let refused = match domain {
        Ok(domain) => {
            writeln!(
                serial,
                "Domain configure: id={domain} {name} guarantee={guarantee} limit={limit}"
            )
            .unwrap();
            return Ok((0, 0));
        }
        Err(status) => status,
    };
    if matches!(refused, TASK_OVERCOMMIT | TASK_BAD_ARGUMENT) {
        writeln!(
            serial,
            "Domain configure refused: {name} guarantee={guarantee} limit={limit} status={refused}"
        )
        .unwrap();
    }
    Err(refused)
}

/// The guarantee and limit of `resource` for the domain in `slot`.
fn quotas(index: usize, resource: Resource, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?
            .domain
            .index();
        Ok((
            state.tree.guarantee(resource, domain),
            state.tree.limit(resource, domain),
        ))
    })
}
