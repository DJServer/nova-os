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
        Capabilities, Capability, CapabilityError, Domains, Error, Id, MAX_DOMAINS, Namespace,
        NamespaceError, QuotaError, RESOURCES, ROOT, Record, Resource, SYSTEM, Store, rights,
    },
    objects::{Filled, MAX_TASKS},
    smp::CpuMask,
    user::{
        TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_DOMAIN_CONFIGURE, TASK_DOMAIN_CPU,
        TASK_DOMAIN_CPU_QUOTAS, TASK_DOMAIN_CPU_SET, TASK_DOMAIN_CPU_WEIGHT, TASK_DOMAIN_CREATE,
        TASK_DOMAIN_DESTROY, TASK_DOMAIN_DISK, TASK_DOMAIN_DISK_USAGE, TASK_DOMAIN_IO,
        TASK_DOMAIN_IO_USAGE, TASK_DOMAIN_MEMORY, TASK_DOMAIN_NAMESPACE, TASK_DOMAIN_QUERY,
        TASK_DOMAIN_QUOTAS, TASK_DOMAIN_RELEASE, TASK_DOMAIN_SPAWN, TASK_DOMAIN_SPAWN_PACKAGE,
        TASK_DOMAIN_TIME, TASK_NO_MEMORY, TASK_NOT_FOUND, TASK_OK, TASK_OVER_LIMIT,
        TASK_OVERCOMMIT,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Program, Programs, Runtime, TASK_COUNT, authority::Authority, buffers, children, mailboxes,
    slots::Tasks, with_bootstrap, with_runtime, with_runtime_mut,
};
use crate::paging;
use nova_abi::time::{CPU_PERIOD_US, SYSTEM_CPU_US};

const _: () = assert!(MAX_DOMAINS.is_multiple_of(64));

/// A created domain's page of kernel object memory: the frame that backs
/// it, owned by the page itself, and the record.
struct Page {
    frame: PhysicalFrame,
    record: Record,
}

const _: () = assert!(size_of::<Page>() <= super::objects::RECORD_BYTES);

fn record_page(index: usize) -> usize {
    crate::paging::object_layout()
        .domain_page(index)
        .expect("a domain slot has an object page")
}

fn page(index: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging::object_address(record_page(index)) as usize)
}

/// The records of one tree: the permanent ones here, created ones in object
/// pages. A slot is filled from `put` to `take`, and a filled slot's object
/// page is mapped and holds its record. A page is mapped by
/// [`map_record_page`] before its slot is filled and unmapped by
/// [`unmap_record_page`] after it is emptied.
struct Records {
    permanent: [Option<Record>; 2],
    /// The created slots that hold a record.
    filled: super::objects::Index,
}

impl Store for Records {
    fn capacity(&self) -> usize {
        paging::object_layout().domains()
    }
    fn get(&self, index: usize) -> Option<&Record> {
        if index <= SYSTEM {
            return self.permanent[index].as_ref();
        }
        self.filled.contains(index).then(|| {
            // SAFETY: A filled slot's page is mapped and holds an initialized
            // record that only this tree, owned by the BSP runtime, reaches.
            unsafe { &(*page(index)).record }
        })
    }

    fn get_mut(&mut self, index: usize) -> Option<&mut Record> {
        if index <= SYSTEM {
            return self.permanent[index].as_mut();
        }
        self.filled.contains(index).then(|| {
            // SAFETY: As in `get`, and `&mut self` makes this access unique.
            unsafe { &mut (*page(index)).record }
        })
    }

    fn put(&mut self, index: usize, record: Record) {
        if index <= SYSTEM {
            assert!(self.permanent[index].replace(record).is_none());
            return;
        }
        assert!(
            paging::object_mapped(record_page(index)),
            "a record needs its page"
        );
        // SAFETY: The runtime just mapped this record. Page excludes the
        // index tail and removal precedes unmap under the same lock.
        let inserted = unsafe { self.filled.fill(index) };
        assert!(inserted, "slot already filled");
        // SAFETY: The page was mapped for this empty slot; Record has no drop.
        unsafe { ptr::addr_of_mut!((*page(index)).record).write(record) };
    }

    fn take(&mut self, index: usize) -> Record {
        assert!(index > SYSTEM, "the permanent records stay");
        assert!(self.filled.empty(index), "slot is empty");
        // SAFETY: The filled slot's mapped page holds its record, which is
        // copied out before the page is unmapped.
        unsafe { ptr::addr_of!((*page(index)).record).read() }
    }
}

/// Allocate and map the object page of slot `index`. Return how many
/// recycled frames it reused.
fn map_record_page(programs: &mut Programs, index: usize) -> Result<usize, u64> {
    let (frame, reused) = super::objects::map(programs, record_page(index))?;
    // SAFETY: The page was just mapped for this empty slot, and keeps its
    // frame until `unmap_record_page` takes it back.
    unsafe { ptr::addr_of_mut!((*page(index)).frame).write(frame) };
    Ok(reused)
}

/// Unmap slot `index`'s object page, whose record was taken, and return its
/// frame scrubbed.
fn unmap_record_page(programs: &mut Programs, index: usize) {
    // SAFETY: The page holds the frame `map_record_page` stored, and nothing
    // refers into the page once its record is taken.
    unsafe {
        let frame = ptr::addr_of!((*page(index)).frame).read();
        super::objects::unmap(programs, record_page(index), frame);
    }
}

/// The object page of task slot `slot`'s capability table, after the
/// domain records.
fn table_index(slot: usize) -> usize {
    crate::paging::object_layout()
        .table_page(slot)
        .expect("a task slot has a table page")
}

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
    let mapped = super::objects::map(programs, table_index(slot))?;
    // SAFETY: The table page was just mapped for this task slot, whose state
    // keeps the frame until `unmap_table` takes it back.
    unsafe { table(slot).write(capabilities) };
    Ok(mapped)
}

/// Unmap task slot `slot`'s capability table and return `frame`, which
/// backs it, scrubbed.
fn unmap_table(programs: &mut Programs, slot: usize, frame: PhysicalFrame) {
    // SAFETY: No reference into the table outlives a domain operation.
    unsafe { super::objects::unmap(programs, table_index(slot), frame) };
}

/// What a task slot's domains are charged for it, kept in its record
/// (ADR 0103).
pub(super) struct Charge {
    /// The domain slot of the live task.
    pub(super) domain: Option<usize>,
    /// The frames of the live task's address space, all charged to its
    /// domain.
    frames: u64,
    /// The frame of the task's capability table, charged to its domain.
    /// Only the domain supervisor's program has tables.
    table: Option<PhysicalFrame>,
    /// The domain slot charged one frame for the slot's paged record, from
    /// the child's admission until its parent collects it. A destroyed
    /// domain's charge is dropped, and the record stays until collected.
    record: Option<usize>,
}

impl Charge {
    pub(super) const fn new() -> Self {
        Self {
            domain: None,
            frames: 0,
            table: None,
            record: None,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.domain.is_none() && self.frames == 0 && self.table.is_none() && self.record.is_none()
    }

    /// The frames task slot's table holds beside its address space.
    fn table_frames(&self) -> u64 {
        u64::from(self.table.is_some())
    }
}

/// The domain slot that live task `slot` belongs to.
impl State {
    /// Whether the next disk request of domain `index` may start (ADR 0130).
    pub(super) fn admit_io(&self, index: usize) -> nova_abi::domains::IoAdmission {
        self.tree.admit_io(index)
    }

    pub(super) fn has_io_reservations(&self) -> bool {
        self.tree.has_io_reservations()
    }

    pub(super) fn ready_io_reservation(&self, tasks: &Tasks) -> bool {
        self.tree.has_io_reservations()
            && tasks.slots().any(|slot| {
                tasks.is_runnable(slot)
                    && tasks
                        .task(slot)
                        .charge
                        .domain
                        .is_some_and(|d| self.tree.io_priority(d))
            })
    }

    pub(super) fn sector_budget(&self, index: usize) -> u64 {
        self.tree.io_sector_budget(index)
    }

    /// Charge one request of `sectors` to domain `index` and those above.
    pub(super) fn charge_io(&mut self, index: usize, sectors: u64) {
        self.tree.charge_io(index, sectors);
    }

    /// End the disk I/O period.
    pub(super) fn roll_io(&mut self) {
        self.tree.roll_io();
    }
}

pub(super) fn domain_of(tasks: &Tasks, slot: usize) -> usize {
    tasks
        .task(slot)
        .charge
        .domain
        .expect("a live task has a domain")
}

pub(super) struct State {
    #[cfg(feature = "period-probe")]
    samples: [Option<periods::Sample>; 2],
    tree: Domains<Records>,
    /// The domain slot that the spawn in progress places its child in,
    /// instead of the spawner's.
    pub(super) target: Option<usize>,
    pub(super) defer_package: bool,
}

/// The frames the domain supervisor's tree may hold: a small machine, so
/// that the test can exhaust it (ADR 0096). Other programs' trees, the
/// supervisor's scale scenario among them (ADR 0105), hold every frame the
/// allocator can supply.
const DOMAINS_CAPACITY: u64 = 48;

impl State {
    /// The tree of a new program, whose first tasks in `tasks` join the
    /// system domain with the frames of their address spaces, which the
    /// system domain is guaranteed with their task slots. The tree may hold
    /// those and the `available` frames of the allocator, every entry of the
    /// kernel tables the program uses and every domain slot. The domain
    /// supervisor also holds the root's capability.
    ///
    /// The supervisor's capability table is allocated here and charged to
    /// the system domain with its first frames. Return the state and the
    /// fresh frames the table took, which return to the pool at the end.
    pub(super) fn new(
        program: Program,
        tasks: &mut Tasks,
        programs: &mut Programs,
    ) -> (Self, usize) {
        let mut fresh = 0;
        if program.supervises_domains() {
            let (frame, reused) = map_table(programs, children::PARENT_SLOT, Capabilities::new())
                .expect("cannot allocate the supervisor's capability table");
            tasks.task_mut(children::PARENT_SLOT).charge.table = Some(frame);
            fresh = 1 - reused;
        }
        let frames: [Option<u64>; TASK_COUNT] = core::array::from_fn(|slot| {
            tasks.space(slot).map(|task| task.allocated_frames() as u64)
        });
        let table_frames = u64::from(program.supervises_domains());
        let available = programs.allocator.available_frames();
        let first = frames.iter().flatten().sum::<u64>() + table_frames;
        let mut capacity = first + available;
        if program == Program::Domains {
            capacity = capacity.min(DOMAINS_CAPACITY);
        }
        let first_tasks = frames.iter().flatten().count() as u64;
        let tasks_capacity = first_tasks + children::capacity(program) as u64;
        let layout = paging::object_layout();
        let (buffers, mut grants) = if program.shares_buffers() {
            let buffers = layout.buffers() as u64;
            (buffers, buffers * layout.tasks() as u64)
        } else {
            (0, 0)
        };
        // Only the domain supervisor's tasks create mailboxes (ADR 0104).
        let mailboxes = if program.supervises_domains() {
            let mailboxes = layout.mailboxes() as u64;
            grants += mailboxes * layout.tasks() as u64;
            mailboxes
        } else {
            0
        };
        let mut capacities = [0; RESOURCES];
        let mut system = [0; RESOURCES];
        for (resource, (all, guaranteed)) in [
            (Resource::Frames, (capacity, first)),
            (Resource::Tasks, (tasks_capacity, first_tasks)),
            // The root and the system domain are permanent and charged to
            // nobody.
            (Resource::Domains, (layout.domains() as u64 - 2, 0)),
            (Resource::Buffers, (buffers, 0)),
            (Resource::Grants, (grants, 0)),
            (Resource::Mailboxes, (mailboxes, 0)),
        ] {
            capacities[resource.index()] = all;
            system[resource.index()] = guaranteed;
        }
        let tree = Domains::new(
            Records {
                permanent: [None; 2],
                filled: super::objects::Index::new(record_page, nova_abi::objects::Layout::domains),
            },
            capacities,
            system,
        );
        let mut tree = tree;
        // Every CPU that runs tasks gives one period per period; the system
        // domain keeps a tenth of one CPU (ADR 0122).
        let cpus = 1 + crate::ap::loans::idle_cpus().count() as u64;
        // The observer reserves an AP after publication. Do not advertise
        // its period for admission, even before it claims the request.
        let reserved = u64::from(crate::ap::observer::enabled() && cpus > 1);
        tree.set_cpu_supply(
            cpus * CPU_PERIOD_US,
            (cpus - reserved) * CPU_PERIOD_US,
            SYSTEM_CPU_US,
        );
        let mut state = Self {
            #[cfg(feature = "period-probe")]
            samples: [None; 2],
            tree,
            target: None,
            defer_package: false,
        };
        for (slot, frames) in frames.into_iter().enumerate() {
            if let Some(frames) = frames {
                state.place(tasks, slot, SYSTEM, frames);
                // Bootstrap tasks can enter user mode directly without a ready-queue insertion.
                tasks
                    .space(slot)
                    .expect("boot task")
                    .set_domain(SYSTEM as u16);
            }
        }
        if program.supervises_domains() {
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
    /// The domain slot that task `slot`'s capability `capability` names,
    /// if the capability carries the `needed` rights.
    pub(super) fn checked(&self, slot: usize, capability: u64, needed: u8) -> Result<usize, u64> {
        self.capabilities(slot)
            .check(&self.tree, capability, needed)
            .map(|capability| capability.domain.index())
            .map_err(status)
    }

    /// Whether domain slot `domain` holds a domain that a destroy removed
    /// and that is not yet freed.
    /// The namespace of task `slot`'s domain (ADR 0128).
    pub(super) fn namespace(&self, tasks: &Tasks, slot: usize) -> Option<Namespace> {
        self.tree.namespace(domain_of(tasks, slot))
    }

    /// The namespace that domain `domain` has in effect.
    pub(super) fn namespace_of(&self, domain: usize) -> Option<Namespace> {
        self.tree.namespace(domain)
    }

    /// The domain in task `slot`'s capability slot `capability`, if the
    /// task may bind it to a namespace of `owner`: it holds the configure
    /// right and is outside the domain, and the tree's rules allow it.
    pub(super) fn bindable(
        &self,
        tasks: &Tasks,
        slot: usize,
        capability: u64,
        owner: u64,
    ) -> Result<usize, u64> {
        let domain = self
            .capabilities(slot)
            .check(&self.tree, capability, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        if self.tree.within(domain_of(tasks, slot), domain) {
            return Err(TASK_DENIED);
        }
        self.tree
            .check_bind(domain, owner)
            .map_err(super::vfs::namespace_status)?;
        Ok(domain)
    }

    /// The domain in task `slot`'s capability slot `capability`, with the
    /// namespace whose owner's disk quota the task may set: the domain must
    /// hold its own namespace, with none above it, and the task needs the
    /// configure right and must be outside the domain (ADR 0129).
    pub(super) fn disk_owner(
        &self,
        tasks: &Tasks,
        slot: usize,
        capability: u64,
    ) -> Result<(usize, Namespace), u64> {
        let domain = self
            .capabilities(slot)
            .check(&self.tree, capability, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        if self.tree.within(domain_of(tasks, slot), domain) {
            return Err(TASK_DENIED);
        }
        let namespace = self.tree.top_namespace(domain).ok_or(TASK_DENIED)?;
        Ok((domain, namespace))
    }

    /// The namespace in effect for the domain in task `slot`'s capability
    /// slot `capability`, which the task may read.
    pub(super) fn readable_namespace(
        &self,
        slot: usize,
        capability: u64,
    ) -> Result<Namespace, u64> {
        let domain = self
            .capabilities(slot)
            .check(&self.tree, capability, rights::READ)
            .map_err(status)?
            .domain
            .index();
        self.tree.namespace(domain).ok_or(TASK_NOT_FOUND)
    }

    pub(super) fn bind(
        &mut self,
        domain: usize,
        namespace: Namespace,
    ) -> Result<(), NamespaceError> {
        self.tree.bind(domain, namespace)
    }

    pub(super) fn removed(&self, domain: usize) -> bool {
        self.tree.removed(domain)
    }

    fn capabilities(&self, slot: usize) -> &Capabilities {
        assert!(
            paging::object_mapped(table_index(slot)),
            "the task has no capability table"
        );
        // SAFETY: A task's table page is mapped while its record holds the
        // table's frame, and is reached only through this state.
        unsafe { &*table(slot) }
    }

    /// Task slot `slot`'s capability table for change, with the tree that
    /// checks it.
    fn capabilities_mut(&mut self, slot: usize) -> (&mut Capabilities, &Domains<Records>) {
        assert!(
            paging::object_mapped(table_index(slot)),
            "the task has no capability table"
        );
        // SAFETY: As in `capabilities`; `&mut self` makes the access unique,
        // and the page is not part of the tree.
        (unsafe { &mut *table(slot) }, &self.tree)
    }

    /// Record a new task of `frames` frames in domain slot `domain`, without
    /// changing its capabilities. Only a task slot and frames that a retired
    /// task of the same domain returned just before are placed without
    /// admission.
    pub(super) fn place(&mut self, tasks: &mut Tasks, slot: usize, domain: usize, frames: u64) {
        let charge = &mut tasks.task_mut(slot).charge;
        assert!(charge.domain.is_none(), "task slot already placed");
        charge.domain = Some(domain);
        charge.frames = frames;
        let table = charge.table_frames();
        self.charge(Resource::Tasks, domain, 1);
        self.charge(Resource::Frames, domain, frames + table);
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

    /// Give a placed task in `domain` a member capability for it in its
    /// slot 0, if it has a capability table.
    fn join(&mut self, tasks: &Tasks, slot: usize, domain: Id) {
        assert!(self.tree.is_live(domain));
        assert_eq!(tasks.task(slot).charge.domain, Some(domain.index()));
        if tasks.task(slot).charge.table.is_some() {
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
    /// more frame for the domain (ADR 0100). A child in a paged slot gets
    /// its record, one more frame again (ADR 0103). Return the fresh frames
    /// these take, which return to the pool when the task retires and its
    /// parent collects it.
    pub(super) fn admit_task(
        &mut self,
        programs: &mut Programs,
        tasks: &mut Tasks,
        slot: usize,
        spawner: usize,
        frames: u64,
    ) -> Result<usize, u64> {
        let domain = self
            .target
            .take()
            .unwrap_or_else(|| domain_of(tasks, spawner));
        let table = tasks.task(spawner).charge.table.is_some();
        let paged = slot >= TASK_COUNT;
        self.admit(Resource::Tasks, domain, 1)?;
        self.admit(
            Resource::Frames,
            domain,
            frames + u64::from(table) + u64::from(paged),
        )?;
        let mut taken = 0;
        if paged {
            // The spawner counts recycled frames reused across the whole
            // launch, so a record or table counts one frame here.
            tasks.create(programs, slot)?;
            taken += 1;
            tasks.task_mut(slot).charge.record = Some(domain);
            self.charge(Resource::Frames, domain, 1);
        }
        if table {
            assert!(
                tasks.task(slot).charge.table.is_none(),
                "task slot already has a table"
            );
            match map_table(programs, slot, Capabilities::new()) {
                Ok((frame, _)) => {
                    tasks.task_mut(slot).charge.table = Some(frame);
                    taken += 1;
                }
                Err(status) => {
                    if paged {
                        self.release_record(programs, tasks, slot);
                    }
                    return Err(status);
                }
            }
        }
        self.place(tasks, slot, domain, frames);
        let id = self.tree.id(domain).expect("a member's domain is live");
        self.join(tasks, slot, id);
        Ok(taken)
    }

    /// Charge frames that task `slot` added to its address space.
    pub(super) fn grow(&mut self, tasks: &mut Tasks, slot: usize, frames: u64) {
        let domain = domain_of(tasks, slot);
        tasks.task_mut(slot).charge.frames += frames;
        self.charge(Resource::Frames, domain, frames);
    }

    /// Return frames that task `slot` removed from its address space.
    pub(super) fn shrink(&mut self, tasks: &mut Tasks, slot: usize, frames: u64) {
        let domain = domain_of(tasks, slot);
        let charge = &mut tasks.task_mut(slot).charge;
        charge.frames = charge
            .frames
            .checked_sub(frames)
            .expect("a task returned more frames than it held");
        self.uncharge(Resource::Frames, domain, frames);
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
    /// [`State::release_table`]. A paged record stays charged until its
    /// parent collects it.
    /// Its CPU time, `cycles`, stays with its domain (ADR 0121).
    pub(super) fn retire(&mut self, tasks: &mut Tasks, slot: usize, reclaimed: u64, cycles: u64) {
        let charge = &mut tasks.task_mut(slot).charge;
        let domain = charge.domain.take().expect("a live task has a domain");
        assert_eq!(
            charge.frames, reclaimed,
            "a task's charge must match the frames it returned"
        );
        charge.frames = 0;
        let table = charge.table_frames();
        self.uncharge(Resource::Frames, domain, reclaimed + table);
        self.uncharge(Resource::Tasks, domain, 1);
        self.tree.charge_time(domain, cycles);
    }

    /// The CPU time, in TSC cycles, that every domain holds: after
    /// [`Self::finish`], that of every retired task.
    pub(super) fn time(&self) -> u64 {
        self.tree.total_time(ROOT)
    }

    /// Return the capability table of retired task slot `slot`, after its
    /// address space, so that its frames return in the order the smoke check
    /// expects.
    pub(super) fn release_table(
        &mut self,
        programs: &mut Programs,
        tasks: &mut Tasks,
        slot: usize,
    ) {
        let charge = &mut tasks.task_mut(slot).charge;
        assert!(charge.domain.is_none(), "the task is still placed");
        if let Some(frame) = charge.table.take() {
            unmap_table(programs, slot, frame);
        }
    }

    /// Return the record of paged slot `slot`, whose task retired and whose
    /// parent collected it, and the frame its domain was charged for it.
    pub(super) fn release_record(
        &mut self,
        programs: &mut Programs,
        tasks: &mut Tasks,
        slot: usize,
    ) {
        let charge = &mut tasks.task_mut(slot).charge;
        assert!(charge.domain.is_none() && charge.table.is_none());
        if let Some(domain) = charge.record.take() {
            self.uncharge(Resource::Frames, domain, 1);
        }
        tasks.destroy(programs, slot);
    }

    /// Drop the record charges of the removed domains, which a destroy just
    /// detached below one top domain. Their records stay until their parent
    /// collects them.
    fn drop_record_charges(&mut self, tasks: &mut Tasks) {
        let slots: Filled<{ MAX_TASKS / 64 }> = collect_slots(tasks.slots().filter(|&slot| {
            tasks
                .task(slot)
                .charge
                .record
                .is_some_and(|domain| self.tree.removed(domain))
        }));
        for slot in slots.iter() {
            let domain = tasks
                .task_mut(slot)
                .charge
                .record
                .take()
                .expect("a selected record is charged");
            self.uncharge(Resource::Frames, domain, 1);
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
    /// retired and been collected, and check that nothing stays charged.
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

    fn tasks_within(&self, tasks: &Tasks, top: usize) -> u64 {
        tasks
            .slots()
            .filter_map(|slot| tasks.task(slot).charge.domain)
            .filter(|&domain| self.tree.within(domain, top))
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

/// The set of `slots`.
pub(super) fn collect_slots(slots: impl Iterator<Item = usize>) -> Filled<{ MAX_TASKS / 64 }> {
    let mut set = Filled::new();
    for slot in slots {
        assert!(set.fill(slot));
    }
    set
}

/// The units of `resource` that live domain slot `top` and its subtree
/// hold, counted from the address spaces, tables, buffers and records
/// themselves.
fn held(runtime: &Runtime, resource: Resource, top: usize) -> u64 {
    let state = &runtime.domains;
    let tasks = &runtime.tasks;
    let inside = |domain: usize| state.tree.within(domain, top);
    let members = || {
        tasks
            .slots()
            .filter(move |&slot| tasks.task(slot).charge.domain.is_some_and(inside))
    };
    match resource {
        Resource::Frames => {
            let spaces: u64 = members()
                .filter_map(|slot| tasks.space(slot))
                .map(|task| task.allocated_frames() as u64)
                .sum();
            let tables: u64 = members()
                .map(|slot| tasks.task(slot).charge.table_frames())
                .sum();
            // A paged task record is charged until its parent collects it.
            let records = tasks
                .slots()
                .filter(|&slot| tasks.task(slot).charge.record.is_some_and(inside))
                .count() as u64;
            // Each domain below `top` has a record page charged to its
            // parent.
            spaces
                + tables
                + records
                + buffers::charged_pages(runtime, inside)
                + mailboxes::charged_pages(runtime, inside)
                + state.created_below(top)
        }
        Resource::Tasks => members()
            .filter(|&slot| tasks.space(slot).is_some())
            .count() as u64,
        Resource::Domains => state.created_below(top),
        Resource::Buffers => buffers::charged_buffers(runtime, inside),
        Resource::Grants => {
            buffers::charged_grants(runtime, inside) + mailboxes::charged_grants(runtime, inside)
        }
        Resource::Mailboxes => mailboxes::charged_mailboxes(runtime, inside),
    }
}

fn status(error: CapabilityError) -> u64 {
    match error {
        CapabilityError::NotFound => TASK_NOT_FOUND,
        CapabilityError::Denied => TASK_DENIED,
        CapabilityError::Full => TASK_BUSY,
    }
}

/// Serve a domain query, usage, quota or release call of task `index` from
/// its lent slice on an AP, which holds the kernel lock (ADR 0119). None
/// maps or unmaps anything or touches the caller's memory. Return false for
/// any other operation.
pub(super) fn serve(runtime: &mut Runtime, context: &mut x86::UserContext, index: usize) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_DOMAIN_QUERY
            | TASK_DOMAIN_MEMORY
            | TASK_DOMAIN_QUOTAS
            | TASK_DOMAIN_RELEASE
            | TASK_DOMAIN_TIME
    ) {
        return false;
    }
    let (slot, _) = context.arguments();
    let result = if !runtime.authority(index).contains(Authority::DOMAINS) {
        Err(TASK_DENIED)
    } else {
        match operation {
            TASK_DOMAIN_QUERY => query_in(runtime, index, slot),
            TASK_DOMAIN_RELEASE => release_in(runtime, index, slot),
            TASK_DOMAIN_TIME => time_in(runtime, index, slot),
            _ => match Resource::decode(slot) {
                None => Err(TASK_BAD_ARGUMENT),
                Some((resource, slot)) if operation == TASK_DOMAIN_MEMORY => {
                    usage_in(runtime, index, resource, slot)
                }
                Some((resource, slot)) => quotas_in(runtime, index, resource, slot),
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

/// Serve a domain operation for task `index` of the running program. Return
/// false for any other operation.
pub(super) fn control(
    context: &mut x86::UserContext,
    index: usize,
    caller_root: u64,
    role: Authority,
) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        nova_abi::user::TASK_MANAGER_COMMIT
            | TASK_DOMAIN_CREATE
            | TASK_DOMAIN_DESTROY
            | TASK_DOMAIN_SPAWN
            | TASK_DOMAIN_QUERY
            | TASK_DOMAIN_MEMORY
            | TASK_DOMAIN_CONFIGURE
            | TASK_DOMAIN_QUOTAS
            | TASK_DOMAIN_RELEASE
            | TASK_DOMAIN_TIME
            | TASK_DOMAIN_CPU
            | TASK_DOMAIN_CPU_QUOTAS
            | TASK_DOMAIN_CPU_WEIGHT
            | TASK_DOMAIN_CPU_SET
            | TASK_DOMAIN_NAMESPACE
            | TASK_DOMAIN_DISK
            | TASK_DOMAIN_DISK_USAGE
            | TASK_DOMAIN_IO
            | TASK_DOMAIN_IO_USAGE
            | TASK_DOMAIN_SPAWN_PACKAGE
    ) {
        return false;
    }
    // SAFETY: The BSP is in a user interrupt gate with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    let (slot, argument) = context.arguments();
    let length = context.value();
    let result = if !role.contains(Authority::DOMAINS) {
        Err(TASK_DENIED)
    } else {
        match operation {
            nova_abi::user::TASK_MANAGER_COMMIT => {
                manager_commit(index, caller_root, slot, argument, length)
            }
            TASK_DOMAIN_CREATE => create(&mut serial, index, slot, caller_root),
            TASK_DOMAIN_DESTROY => destroy(&mut serial, index, slot, caller_root),
            TASK_DOMAIN_SPAWN => spawn(&mut serial, index, slot, argument, length, caller_root),
            TASK_DOMAIN_SPAWN_PACKAGE => {
                spawn_package(&mut serial, index, slot, argument, length, caller_root)
            }
            TASK_DOMAIN_QUERY => query(index, slot),
            TASK_DOMAIN_RELEASE => release(index, slot),
            TASK_DOMAIN_TIME => with_runtime(|runtime| time_in(runtime, index, slot)),
            TASK_DOMAIN_CPU => configure_cpu(&mut serial, index, slot, argument, length),
            TASK_DOMAIN_CPU_QUOTAS => with_runtime(|runtime| cpu_quotas_in(runtime, index, slot)),
            TASK_DOMAIN_CPU_WEIGHT => cpu_weight(&mut serial, index, slot, argument),
            TASK_DOMAIN_CPU_SET => cpu_set(&mut serial, index, slot, argument),
            TASK_DOMAIN_NAMESPACE => {
                namespace(&mut serial, index, slot, argument, length, caller_root)
            }
            TASK_DOMAIN_DISK => {
                super::vfs::disk(&mut serial, index, caller_root, slot, argument, length)
            }
            TASK_DOMAIN_DISK_USAGE => super::vfs::disk_usage(index, caller_root, slot),
            TASK_DOMAIN_IO => configure_io(&mut serial, index, slot, argument, length),
            TASK_DOMAIN_IO_USAGE => io_usage(index, slot),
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
    let result = with_bootstrap(caller_root, |runtime| {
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
            Ok(id) => {
                crate::cputime::add_domain(new, Some(parent.index()));
                id
            }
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

mod accounting;
#[cfg(feature = "period-probe")]
pub(super) mod periods;
use accounting::{query, query_in, time_in};

/// Empty the caller's capability slot. The domain stays.
fn release(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime_mut(|runtime| release_in(runtime, index, slot))
}

fn release_in(runtime: &mut Runtime, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    let state = &mut runtime.domains;
    state
        .capabilities(index)
        .check(&state.tree, slot, 0)
        .map_err(status)?;
    state.capabilities_mut(index).0.remove(slot);
    Ok((0, 0))
}

/// The units of `resource` charged to the domain in `slot` with its
/// subtree, and to the domain itself. The tree must match what the subtree
/// actually holds.
fn usage(index: usize, resource: Resource, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| usage_in(runtime, index, resource, slot))
}

fn usage_in(
    runtime: &Runtime,
    index: usize,
    resource: Resource,
    slot: u64,
) -> Result<(u64, u64), u64> {
    {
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
    }
}

fn spawn(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    address: u64,
    length: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    // Only a session's leader manages children.
    if !with_runtime(|runtime| runtime.authority(index).contains(Authority::LEADER)) {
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

/// Start an installed package in a tenant's domain for the resource
/// manager: `lengths` holds the name's length in bits 15–0 and the
/// arguments' in bits 31–16 (ADR 0131).
fn spawn_package(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    address: u64,
    lengths: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    if !with_runtime(|runtime| {
        runtime
            .authority(index)
            .contains(Authority::MANAGER.union(Authority::LEADER))
    }) {
        return Err(TASK_DENIED);
    }
    let defer = lengths & nova_abi::user::MANAGER_PENDING != 0;
    let lengths = lengths & !nova_abi::user::MANAGER_PENDING;
    if lengths >> 32 != 0 {
        return Err(TASK_BAD_ARGUMENT);
    }
    let domain = with_runtime(|runtime| {
        let state = &runtime.domains;
        state
            .capabilities(index)
            .check(&state.tree, slot, rights::SPAWN)
            .map(|capability| capability.domain)
            .map_err(status)
    })?;
    // A workload runs in a tenant, never beside the manager in the root or
    // the system domain, whose tasks are not governed.
    if matches!(domain.index(), ROOT | SYSTEM) {
        return Err(TASK_DENIED);
    }
    with_runtime_mut(|runtime| {
        runtime.domains.target = Some(domain.index());
        runtime.domains.defer_package = defer;
    });
    let spawned = children::spawn_package(
        serial,
        caller_root,
        address,
        lengths & 0xffff,
        lengths >> 16,
    );
    with_runtime_mut(|runtime| {
        runtime.domains.target = None;
        runtime.domains.defer_package = false;
    });
    let id = spawned?;
    writeln!(
        serial,
        "Domain package: task={id} domain={}",
        domain.index()
    )
    .unwrap();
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
        if state.tree.within(domain_of(&runtime.tasks, index), top) {
            return Err(TASK_DENIED);
        }
        let frames = state.tree.total(Resource::Frames, top);
        let removed = match state.tree.destroy(capability.domain) {
            Ok(removed) => removed,
            Err(Error::Permanent) => return Err(TASK_DENIED),
            Err(Error::Stale | Error::Full | Error::Depth) => return Err(TASK_NOT_FOUND),
        };
        state.capabilities_mut(index).0.remove(slot);
        // A destroyed tenant's exclusive CPUs return to the shared pool.
        if crate::cpusets::holds(top) {
            let cpus = crate::cpusets::release(top);
            runtime.tasks.change_sets(&cpus, top as u16, || ());
        }
        let state = &runtime.domains;
        let tasks = &runtime.tasks;
        let victims = collect_slots(tasks.live().filter(|&task| {
            tasks
                .task(task)
                .charge
                .domain
                .is_some_and(|domain| state.tree.removed(domain))
        }));
        Ok((capability.domain, removed, victims, frames))
    })?;
    let mut cancelled = 0;
    for task in victims.iter() {
        if children::cancel(serial, task) {
            cancelled += 1;
        }
    }
    // Teardown returned every task's charges; the records go last, and
    // their pages are scrubbed through the frame window.
    let mut reports = mailboxes::Removals::new();
    with_bootstrap(caller_root, |runtime| {
        // The removed domains' mailboxes go with them (ADR 0104).
        mailboxes::destroy_removed(runtime, &mut reports);
        let state = &mut runtime.domains;
        state.drop_record_charges(&mut runtime.tasks);
        state.free_removed(&mut runtime.programs, id.index());
    });
    reports.write(serial);
    writeln!(
        serial,
        "Domain destroy: id={} domains={removed} tasks={cancelled} frames={frames}",
        id.index()
    )
    .unwrap();
    Ok((cancelled, removed as u64))
}

/// Dedicate `cores` whole cores to the child of the root in `slot`, or
/// with zero release its set, and return the logical CPUs of the set in
/// effect (ADR 0125). The rules of [`configure_cpu`] apply. The cores are
/// APs that serve loans, every thread of each, outside other sets and off
/// the BSP's core; too few of them is TASK_BUSY. The domain's guarantee
/// must cover a period per logical CPU.
fn cpu_set(serial: &mut Serial, index: usize, slot: u64, cores: u64) -> Result<(u64, u64), u64> {
    let result = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        let caller = domain_of(&runtime.tasks, index);
        if matches!(domain, ROOT | SYSTEM) || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        let tenant = domain as u16;
        if cores == 0 {
            state
                .tree
                .dedicate_cpus(domain, 0)
                .map_err(|error| quota_status(Resource::Tasks, error))?;
            let cpus = crate::cpusets::release(domain);
            runtime.tasks.change_sets(&cpus, tenant, || ());
            return Ok((domain, CpuMask::EMPTY));
        }
        if crate::cpusets::holds(domain) {
            return Err(TASK_BAD_ARGUMENT);
        }
        let cores = usize::try_from(cores).map_err(|_| TASK_BAD_ARGUMENT)?;
        let cpus = crate::cpusets::choose(cores, runtime.tasks.lending_aps()).ok_or(TASK_BUSY)?;
        state
            .tree
            .dedicate_cpus(domain, cpus.count() as u64 * CPU_PERIOD_US)
            .map_err(|error| quota_status(Resource::Tasks, error))?;
        runtime
            .tasks
            .change_sets(&cpus, tenant, || crate::cpusets::dedicate(domain, &cpus));
        Ok((domain, cpus))
    });
    match result {
        Ok((domain, cpus)) => {
            write!(
                serial,
                "Domain configure: id={domain} cpu set={} apic=",
                cpus.count()
            )
            .unwrap();
            for (position, cpu) in cpus.iter().enumerate() {
                let separator = if position == 0 { "" } else { "," };
                write!(serial, "{separator}{}", crate::cpusets::apic_id(cpu)).unwrap();
            }
            writeln!(serial).unwrap();
            Ok((cpus.count() as u64, 0))
        }
        Err(status) => {
            if matches!(status, TASK_OVERCOMMIT | TASK_BAD_ARGUMENT | TASK_BUSY) {
                writeln!(
                    serial,
                    "Domain configure refused: cpu set={cores} status={status}"
                )
                .unwrap();
            }
            Err(status)
        }
    }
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
        let caller = domain_of(&runtime.tasks, index);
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

/// Split RDI of the disk I/O calls into the capability slot and the unit.
fn io_selector(selector: u64) -> Result<(u64, usize), u64> {
    match selector >> 8 {
        unit @ (nova_abi::user::IO_REQUESTS | nova_abi::user::IO_SECTORS) => {
            Ok((selector & 0xff, unit as usize))
        }
        _ => Err(TASK_BAD_ARGUMENT),
    }
}

/// Set the disk I/O guarantee and limit per period of the domain in the
/// capability slot, or on the root the device's capacity (ADR 0130).
fn configure_io(
    serial: &mut Serial,
    index: usize,
    selector: u64,
    guarantee: u64,
    limit: u64,
) -> Result<(u64, u64), u64> {
    let (slot, unit) = io_selector(selector)?;
    let unit_name = ["requests", "sectors"][unit];
    let result = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        if domain == ROOT {
            // The capacity is the operator's statement of what the device
            // sustains; only a holder of the root's configure right makes it.
            if limit != 0 {
                return Err(TASK_BAD_ARGUMENT);
            }
            state
                .tree
                .set_io_capacity(unit, guarantee)
                .map_err(|error| quota_status(Resource::Tasks, error))?;
            return Ok(domain);
        }
        let caller = domain_of(&runtime.tasks, index);
        if domain == SYSTEM || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        let limit = if limit == 0 { u64::MAX } else { limit };
        state
            .tree
            .configure_io(domain, unit, guarantee, limit)
            .map_err(|error| quota_status(Resource::Tasks, error))?;
        Ok(domain)
    });
    match result {
        Ok(ROOT) => {
            writeln!(
                serial,
                "Domain disk I/O: capacity {guarantee} {unit_name} per period"
            )
            .unwrap();
            Ok((0, 0))
        }
        Ok(domain) => {
            writeln!(
                serial,
                "Domain disk I/O: id={domain} {unit_name} guarantee={guarantee} limit={limit}"
            )
            .unwrap();
            Ok((0, 0))
        }
        Err(status) => Err(status),
    }
}

/// The requests or sectors that the subtree of the domain in the capability
/// slot used, in all and in its busiest period (ADR 0130).
fn io_usage(index: usize, selector: u64) -> Result<(u64, u64), u64> {
    let (slot, unit) = io_selector(selector)?;
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?
            .domain
            .index();
        let io = state.tree.io_quota(domain);
        Ok((io.total[unit], io.peak[unit].max(io.used[unit])))
    })
}

/// Set the CPU guarantee and limit, in microseconds per period, of the
/// domain in `slot`, with the rules of [`configure`] (ADR 0122). A limit
/// below the root's capacity throttles the domain's subtree.
fn configure_cpu(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    guarantee: u64,
    limit: u64,
) -> Result<(u64, u64), u64> {
    let result = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        let caller = domain_of(&runtime.tasks, index);
        if matches!(domain, ROOT | SYSTEM) || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        state
            .tree
            .configure_cpu(domain, guarantee, limit)
            .map_err(|error| quota_status(Resource::Tasks, error))?;
        let capacity = state.tree.cpu_quota(ROOT).limit;
        crate::cputime::set_limit(domain, (limit < capacity).then_some(limit));
        crate::cputime::set_guarantee(domain, guarantee);
        runtime.tasks.reclassify(|id| state.tree.within(id, domain));
        Ok(domain)
    });
    match result {
        Ok(domain) => {
            writeln!(
                serial,
                "Domain configure: id={domain} cpu guarantee={guarantee} limit={limit}"
            )
            .unwrap();
            Ok((0, 0))
        }
        Err(status) => {
            if matches!(status, TASK_OVERCOMMIT | TASK_BAD_ARGUMENT) {
                writeln!(
                    serial,
                    "Domain configure refused: cpu guarantee={guarantee} limit={limit} status={status}"
                )
                .unwrap();
            }
            Err(status)
        }
    }
}

/// The CPU guarantee and limit, in microseconds per period, of the domain
/// in `slot`.
/// Set the CPU weight of the domain in `slot` to `weight`, or only read it
/// if `weight` is zero, and return the weight in effect (ADR 0124).
/// Bind a domain to a namespace (ADR 0128). RDI holds the capability slot
/// in bits 7–0 and the path's length in bits 15–8.
fn namespace(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    packet: u64,
    owner: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    if slot >> 16 != 0 {
        return Err(TASK_BAD_ARGUMENT);
    }
    let (domain, namespace) =
        super::vfs::bind(index, caller_root, slot & 0xff, packet, slot >> 8, owner)?;
    writeln!(
        serial,
        "Domain namespace: id={domain} directory={} owner={}",
        namespace.root, namespace.owner
    )
    .unwrap();
    Ok((namespace.root, 0))
}

fn cpu_weight(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    weight: u64,
) -> Result<(u64, u64), u64> {
    let result = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let right = if weight == 0 {
            rights::READ
        } else {
            rights::CONFIGURE
        };
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, right)
            .map_err(status)?
            .domain
            .index();
        if weight == 0 {
            return Ok((domain, state.tree.cpu_quota(domain).weight, false));
        }
        let caller = domain_of(&runtime.tasks, index);
        if matches!(domain, ROOT | SYSTEM) || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        state
            .tree
            .set_cpu_weight(domain, weight)
            .map_err(|error| quota_status(Resource::Tasks, error))?;
        crate::cputime::set_weight(domain, weight);
        runtime.tasks.reclassify(|id| state.tree.within(id, domain));
        Ok((domain, weight, true))
    });
    match result {
        Ok((domain, weight, true)) => {
            writeln!(serial, "Domain configure: id={domain} cpu weight={weight}").unwrap();
            Ok((weight, 0))
        }
        Ok((_, weight, false)) => Ok((weight, 0)),
        Err(status) => Err(status),
    }
}

fn cpu_quotas_in(runtime: &Runtime, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    let state = &runtime.domains;
    let domain = state
        .capabilities(index)
        .check(&state.tree, slot, rights::READ)
        .map_err(status)?
        .domain
        .index();
    let quota = state.tree.cpu_quota(domain);
    Ok((quota.guarantee, quota.limit))
}

/// The guarantee and limit of `resource` for the domain in `slot`.
fn quotas(index: usize, resource: Resource, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| quotas_in(runtime, index, resource, slot))
}

fn quotas_in(
    runtime: &Runtime,
    index: usize,
    resource: Resource,
    slot: u64,
) -> Result<(u64, u64), u64> {
    {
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
    }
}

/// Keep admission, durable publication and the first runnable transition
/// under the same runtime lock. No fallible task operation follows publish.
fn manager_commit(
    index: usize,
    caller_root: u64,
    slot: u64,
    address: u64,
    task: u64,
) -> Result<(u64, u64), u64> {
    use crate::storage::data_status;
    use nova_abi::storage::{
        data_volume::{self, DataVolume},
        v2,
    };
    with_bootstrap(caller_root, |runtime| {
        if !runtime
            .authority(index)
            .contains(Authority::MANAGER.union(Authority::LEADER))
        {
            return Err(TASK_DENIED);
        }
        let p = super::vfs::manager_packet(runtime, index, address)?;
        let state = &mut runtime.domains;
        let domain = state
            .capabilities(index)
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        let ns = if domain == ROOT {
            None
        } else {
            Some(state.disk_owner(&runtime.tasks, index, slot)?.1)
        };
        let pending = if task == 0 {
            None
        } else {
            let child = children::live_slot(runtime, task).ok_or(TASK_NOT_FOUND)?;
            let record = runtime.tasks.task(child);
            let target = domain_of(&runtime.tasks, child);
            // A pending workload can also live one level below the tenant.
            // The direct child must inherit exactly the published namespace.
            let nested = runtime.domains.tree.parent_index(target) == Some(domain)
                && runtime.domains.tree.namespace(target) == ns;
            if record.parent != Some(index) || domain == ROOT || (target != domain && !nested) {
                return Err(TASK_DENIED);
            }
            let children::State::Pending { id, context } = record.child else {
                return Err(TASK_BAD_ARGUMENT);
            };
            Some((child, id, context))
        };
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&p[14].to_le_bytes());
        bytes[8..].copy_from_slice(&p[15].to_le_bytes());
        let name = core::str::from_utf8(bytes.get(..p[13] as usize).ok_or(TASK_BAD_ARGUMENT)?)
            .map_err(|_| TASK_BAD_ARGUMENT)?;
        if p[0] & !31 != 0
            || (task != 0 && !nova_abi::ramfs::valid_name(name))
            || (task == 0 && !name.is_empty())
        {
            return Err(TASK_BAD_ARGUMENT);
        }
        let policy = nova_abi::domains::Policy {
            frames: (p[0] & 1 != 0).then_some((p[1], p[2])),
            cpu: (p[0] & 2 != 0).then_some((p[3], p[4])),
            weight: (p[0] & 4 != 0).then_some(p[5]),
            requests: (p[0] & 8 != 0).then_some((p[6], p[7])),
            sectors: (p[0] & 16 != 0).then_some((p[8], p[9])),
        };
        let tree = &mut runtime.domains.tree;
        tree.publish_policy(domain, policy, TASK_OVERCOMMIT, || {
            // SAFETY: The BSP owns the controller, cache and buffers in the
            // task gate. This closure uses only the borrowed volume.
            unsafe {
                crate::storage::with_data_volume(|volume| {
                    let DataVolume::V2(v) = volume else {
                        return Err(TASK_DENIED);
                    };
                    let map = |e| data_status(data_volume::error(e));
                    let parent = v.lookup(["manager"]).map_err(map)?.id;
                    let stage = v.lookup(["manager", "tenants.tmp"]).map_err(map)?.id;
                    let mut moves = [(stage, parent, "tenants.conf"); 3];
                    let mut n = 0;
                    match v.lookup(["manager", "tenants.conf"]) {
                        Ok(old) => {
                            moves[n] = (old.id, parent, "tenants.new");
                            n += 1;
                        }
                        Err(v2::Error::NotFound) => {}
                        Err(e) => return Err(map(e)),
                    }
                    n += 1;
                    if let Some(namespace) = ns
                        && pending.is_some()
                    {
                        let dir = v.lookup(["manager", "pending"]).map_err(map)?;
                        if dir.id != namespace.root || dir.owner != namespace.owner {
                            return Err(TASK_DENIED);
                        }
                        moves[n] = (dir.id, v.lookup(["tenants"]).map_err(map)?.id, name);
                        n += 1;
                    }
                    v.publish(
                        &moves[..n],
                        ns.map(|namespace| (namespace.owner, p[10], p[11], p[12])),
                    )
                    .map_err(map)
                })
            }
        })?;
        if let Some((g, l)) = policy.cpu {
            crate::cputime::set_limit(domain, (l < tree.cpu_quota(ROOT).limit).then_some(l));
            crate::cputime::set_guarantee(domain, g);
        }
        if let Some(w) = policy.weight {
            crate::cputime::set_weight(domain, w);
        }
        if policy.cpu.is_some() || policy.weight.is_some() {
            runtime.tasks.reclassify(|id| tree.within(id, domain));
        }
        if let Some((child, id, context)) = pending {
            runtime.tasks.task_mut(child).child = children::State::Running { id };
            runtime.tasks.set_runnable(child, context);
        }
        Ok((0, 0))
    })
}
