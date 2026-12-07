//! Resource domains of the running program (ADR 0094).
//!
//! The runtime owns one domain tree for the life of a boot-console program.
//! The program's first task belongs to the system domain, and every child
//! joins its spawner's domain unless it is spawned into another one. Each
//! task names domains only through its own capability slots. Every frame
//! of a task's address space and every shared-buffer frame is charged to one
//! domain (ADR 0095), and so is every task slot, created domain, buffer and
//! buffer grant (ADR 0097). Every new charge must fit the guarantees and
//! limits of its resource (ADR 0096). The BSP owns
//! this state with the rest of the runtime and changes it only in task gates
//! with interrupts masked.

use core::fmt::Write;

use nova_abi::{
    domains::{
        Capabilities, Capability, CapabilityError, Domains, Error, Id, Ledger, MAX_DOMAINS,
        QuotaError, Quotas, RESOURCES, ROOT, Resource, SYSTEM, rights,
    },
    user::{
        TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_DOMAIN_CONFIGURE, TASK_DOMAIN_CREATE,
        TASK_DOMAIN_DESTROY, TASK_DOMAIN_MEMORY, TASK_DOMAIN_QUERY, TASK_DOMAIN_QUOTAS,
        TASK_DOMAIN_SPAWN, TASK_NO_MEMORY, TASK_NOT_FOUND, TASK_OK, TASK_OVER_LIMIT,
        TASK_OVERCOMMIT,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Program, Runtime, TASK_COUNT, buffers, children, switch_tracked_root, with_runtime,
    with_runtime_mut,
};

pub(super) struct State {
    tree: Domains,
    /// The domain slot of each live task.
    members: [Option<usize>; TASK_COUNT],
    capabilities: [Capabilities; TASK_COUNT],
    /// Units of each resource charged to each domain itself: frames (ADR
    /// 0095) and kernel table entries (ADR 0097).
    ledgers: [Ledger; RESOURCES],
    /// The frames of each live task's address space, all charged to its
    /// domain.
    task_frames: [u64; TASK_COUNT],
    /// Guarantees and limits of each resource (ADR 0096, ADR 0097).
    quotas: [Quotas; RESOURCES],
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
    /// `available` frames of the allocator, and every entry of the kernel
    /// tables the program uses. The domain supervisor also holds the root's
    /// capability.
    pub(super) fn new(program: Program, frames: [Option<u64>; TASK_COUNT], available: u64) -> Self {
        let first: u64 = frames.iter().flatten().sum();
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
        let tree = Domains::new();
        let mut capabilities = [Capabilities::new(); TASK_COUNT];
        if program == Program::Domains {
            capabilities[children::PARENT_SLOT] = Capabilities::with(Capability {
                domain: tree.id(ROOT).expect("the root is permanent"),
                rights: rights::ALL,
            });
        }
        let mut state = Self {
            tree,
            members: [None; TASK_COUNT],
            capabilities,
            ledgers: [Ledger::new(); RESOURCES],
            task_frames: [0; TASK_COUNT],
            quotas: [
                Quotas::new(capacity, first),
                Quotas::new(tasks, first_tasks),
                // The root and the system domain are permanent and charged
                // to nobody.
                Quotas::new(MAX_DOMAINS as u64 - 2, 0),
                Quotas::new(buffers, 0),
                Quotas::new(grants, 0),
            ],
            target: None,
        };
        for (slot, frames) in frames.into_iter().enumerate() {
            if let Some(frames) = frames {
                state.place(slot, SYSTEM, frames);
            }
        }
        state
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
        self.charge(Resource::Frames, domain, frames);
    }

    /// The units in use and the unused guarantees of `resource` fit in its
    /// capacity.
    fn assert_fits(&self, resource: Resource) {
        let r = resource.index();
        assert!(
            self.quotas[r].fits(&self.tree, &self.ledgers[r], ROOT, 0),
            "domain charges overran the guarantees"
        );
    }

    /// Whether domain slot `domain` may be charged `units` more units of
    /// `resource`.
    pub(super) fn admit(&self, resource: Resource, domain: usize, units: u64) -> Result<(), u64> {
        let r = resource.index();
        self.quotas[r]
            .admit(&self.tree, &self.ledgers[r], domain, units)
            .map_err(|error| quota_status(resource, error))
    }

    /// Move a placed task to `domain` with its charges, and give it a member
    /// capability for that domain in its slot 0.
    fn join(&mut self, slot: usize, domain: Id) {
        assert!(self.tree.is_live(domain));
        let old = self.members[slot].expect("a joining task is placed");
        let frames = self.task_frames[slot];
        self.uncharge(Resource::Tasks, old, 1);
        self.uncharge(Resource::Frames, old, frames);
        self.charge(Resource::Tasks, domain.index(), 1);
        self.charge(Resource::Frames, domain.index(), frames);
        self.members[slot] = Some(domain.index());
        self.capabilities[slot] = Capabilities::with(Capability {
            domain,
            rights: rights::MEMBER,
        });
    }

    /// Admit and place a new task of `frames` frames in the target domain
    /// of a domain spawn, or else in the domain of task `spawner`, with a
    /// member capability for it. The domain must admit a task slot and the
    /// frames.
    pub(super) fn admit_task(
        &mut self,
        slot: usize,
        spawner: usize,
        frames: u64,
    ) -> Result<(), u64> {
        let domain = self
            .target
            .take()
            .unwrap_or_else(|| self.members[spawner].expect("a live spawner has a domain"));
        self.admit(Resource::Tasks, domain, 1)?;
        self.admit(Resource::Frames, domain, frames)?;
        self.place(slot, domain, frames);
        let id = self.tree.id(domain).expect("a member's domain is live");
        self.join(slot, id);
        Ok(())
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
        self.ledgers[resource.index()].charge(domain, units);
        self.assert_fits(resource);
    }

    pub(super) fn uncharge(&mut self, resource: Resource, domain: usize, units: u64) {
        self.ledgers[resource.index()].uncharge(domain, units);
    }

    /// Forget a retired task whose address space returned `reclaimed`
    /// frames, which must be exactly what its domain was charged for it.
    pub(super) fn retire(&mut self, slot: usize, reclaimed: u64) {
        let domain = self.domain_of(slot);
        assert_eq!(
            self.task_frames[slot], reclaimed,
            "a task's charge must match the frames it returned"
        );
        self.uncharge(Resource::Frames, domain, reclaimed);
        self.uncharge(Resource::Tasks, domain, 1);
        self.task_frames[slot] = 0;
        self.members[slot] = None;
        self.capabilities[slot] = Capabilities::new();
    }

    /// Check that a finished program left nothing charged but the domains
    /// it did not destroy, each charged once to its parent.
    pub(super) fn assert_empty(&self) {
        for resource in Resource::ALL {
            let charged = self.ledgers[resource.index()].total(u32::MAX);
            if resource == Resource::Domains {
                assert_eq!(
                    charged,
                    self.created_domains(u32::MAX),
                    "the domain charges must match the domain table"
                );
            } else {
                assert_eq!(
                    charged,
                    0,
                    "a finished program left {} charged",
                    resource.name()
                );
            }
        }
    }

    /// The live domains in `set` other than the root and the system domain.
    fn created_domains(&self, set: u32) -> u64 {
        (0..MAX_DOMAINS)
            .filter(|&index| {
                set & 1 << index != 0
                    && !matches!(index, ROOT | SYSTEM)
                    && self.tree.occupied(index)
            })
            .count() as u64
    }

    fn tasks_within(&self, set: u32) -> u64 {
        self.members
            .iter()
            .flatten()
            .filter(|&&domain| set & 1 << domain != 0)
            .count() as u64
    }
}

/// The units of `resource` that the subtree `set` of domain slot `top`
/// holds, counted from the address spaces, tables and buffers themselves.
fn held(runtime: &Runtime, resource: Resource, top: usize, set: u32) -> u64 {
    let state = &runtime.domains;
    match resource {
        Resource::Frames => {
            let tasks: u64 = (0..TASK_COUNT)
                .filter(|&slot| state.members[slot].is_some_and(|domain| set & 1 << domain != 0))
                .filter_map(|slot| runtime.tasks[slot].as_ref())
                .map(|task| task.allocated_frames() as u64)
                .sum();
            tasks + buffers::charged_pages(runtime, set)
        }
        Resource::Tasks => (0..TASK_COUNT)
            .filter(|&slot| {
                runtime.tasks[slot].is_some()
                    && state.members[slot].is_some_and(|domain| set & 1 << domain != 0)
            })
            .count() as u64,
        // Each created domain is charged to its parent, so a subtree holds
        // every domain in it but its top.
        Resource::Domains => state.created_domains(set) - u64::from(!matches!(top, ROOT | SYSTEM)),
        Resource::Buffers => buffers::charged_buffers(runtime, set),
        Resource::Grants => buffers::charged_grants(runtime, set),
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
            TASK_DOMAIN_CREATE => create(&mut serial, index, slot),
            TASK_DOMAIN_DESTROY => destroy(&mut serial, index, slot, caller_root),
            TASK_DOMAIN_SPAWN => spawn(&mut serial, index, slot, argument, length, caller_root),
            TASK_DOMAIN_QUERY => query(index, slot),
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

/// Create a child of the domain in `slot`, charged to that domain as one
/// domain table entry (ADR 0097).
fn create(serial: &mut Serial, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    let (new_slot, id, parent) = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let parent = state.capabilities[index]
            .check(&state.tree, slot, rights::CREATE)
            .map_err(status)?
            .domain;
        state.admit(Resource::Domains, parent.index(), 1)?;
        let id = state.tree.create(parent).map_err(|_| TASK_BUSY)?;
        for quotas in &mut state.quotas {
            quotas.adopt(&state.tree, id.index());
        }
        match state.capabilities[index].insert(
            &state.tree,
            Capability {
                domain: id,
                rights: rights::ALL,
            },
        ) {
            Ok(new_slot) => {
                state.charge(Resource::Domains, parent.index(), 1);
                Ok((new_slot, id, parent))
            }
            Err(error) => {
                // Without a slot for its capability the domain could never be
                // reached again.
                state
                    .tree
                    .destroy(id)
                    .expect("a new domain can be destroyed");
                Err(status(error))
            }
        }
    })?;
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
        let capability = state.capabilities[index]
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let set = state
            .tree
            .subtree(capability.domain)
            .expect("a checked domain is live");
        Ok((
            state.tasks_within(set),
            u64::from(set.count_ones()) | u64::from(capability.rights) << 8,
        ))
    })
}

/// The units of `resource` charged to the domain in `slot` with its
/// subtree, and to the domain itself. The ledger must match what the
/// subtree actually holds.
fn usage(index: usize, resource: Resource, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let capability = state.capabilities[index]
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let top = capability.domain.index();
        let set = state
            .tree
            .subtree(capability.domain)
            .expect("a checked domain is live");
        let ledger = &state.ledgers[resource.index()];
        let charged = ledger.total(set);
        assert_eq!(
            charged,
            held(runtime, resource, top, set),
            "the domain ledger must match the {} held",
            resource.name()
        );
        Ok((charged, ledger.own(top)))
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
        state.capabilities[index]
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
        let capability = state.capabilities[index]
            .check(&state.tree, slot, rights::DESTROY)
            .map_err(status)?;
        let set = state
            .tree
            .subtree(capability.domain)
            .expect("a checked domain is live");
        // A task cannot destroy the domain it runs in.
        if state.members[index].is_some_and(|domain| set & 1 << domain != 0) {
            return Err(TASK_DENIED);
        }
        let parents: [Option<usize>; MAX_DOMAINS] =
            core::array::from_fn(|domain| state.tree.parent_index(domain));
        let removed = match state.tree.destroy(capability.domain) {
            Ok(removed) => removed,
            Err(Error::Permanent) => return Err(TASK_DENIED),
            Err(Error::Stale | Error::Full) => return Err(TASK_NOT_FOUND),
        };
        state.capabilities[index].remove(slot);
        // Each removed domain returns its table entry to its parent.
        for domain in (0..MAX_DOMAINS).filter(|domain| removed & 1 << domain != 0) {
            let parent = parents[domain].expect("a removed domain was live");
            state.uncharge(Resource::Domains, parent, 1);
        }
        let frames = state.ledgers[Resource::Frames.index()].total(removed);
        let live = live_tasks(runtime);
        let state = &runtime.domains;
        let victims: [bool; TASK_COUNT] = core::array::from_fn(|task| {
            live[task] && state.members[task].is_some_and(|domain| removed & 1 << domain != 0)
        });
        Ok((capability.domain, removed, victims, frames))
    })?;
    let mut cancelled = 0;
    for (task, _) in victims.iter().enumerate().filter(|(_, victim)| **victim) {
        children::cancel(serial, task);
        cancelled += 1;
    }
    if cancelled != 0 {
        // Cancellation reclaims under the bootstrap root.
        switch_tracked_root(caller_root);
    }
    // Teardown returned everything the removed domains were charged.
    with_runtime(|runtime| {
        for ledger in &runtime.domains.ledgers {
            assert_eq!(ledger.total(removed), 0, "a destroyed domain kept a charge");
        }
    });
    let domains = removed.count_ones();
    writeln!(
        serial,
        "Domain destroy: id={} domains={domains} tasks={cancelled} frames={frames}",
        id.index()
    )
    .unwrap();
    Ok((cancelled, u64::from(domains)))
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
        let domain = state.capabilities[index]
            .check(&state.tree, slot, rights::CONFIGURE)
            .map_err(status)?
            .domain
            .index();
        let caller = state.domain_of(index);
        if matches!(domain, ROOT | SYSTEM) || state.tree.within(caller, domain) {
            return Err(TASK_DENIED);
        }
        let r = resource.index();
        state.quotas[r]
            .configure(&state.tree, &state.ledgers[r], domain, guarantee, limit)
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
        let domain = state.capabilities[index]
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?
            .domain
            .index();
        let quotas = &state.quotas[resource.index()];
        Ok((quotas.guarantee(domain), quotas.limit(domain)))
    })
}

const _: () = assert!(MAX_DOMAINS <= 32, "domain sets are 32-bit masks");
