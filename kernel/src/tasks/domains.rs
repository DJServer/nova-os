//! Resource domains of the running program (ADR 0094).
//!
//! The runtime owns one domain tree for the life of a boot-console program.
//! The program's first task belongs to the system domain, and every child
//! joins its spawner's domain unless it is spawned into another one. Each
//! task names domains only through its own capability slots. Every frame
//! of a task's address space and every shared-buffer frame is charged to one
//! domain (ADR 0095), and every new charge must fit the memory guarantees
//! and limits of ADR 0096. The BSP owns
//! this state with the rest of the runtime and changes it only in task gates
//! with interrupts masked.

use core::fmt::Write;

use nova_abi::{
    domains::{
        Capabilities, Capability, CapabilityError, Domains, Error, Id, Ledger, MAX_DOMAINS,
        MemoryError, Quotas, ROOT, SYSTEM, rights,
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
    Program, Runtime, TASK_COUNT, children, switch_tracked_root, with_runtime, with_runtime_mut,
};

pub(super) struct State {
    tree: Domains,
    /// The domain slot of each live task.
    members: [Option<usize>; TASK_COUNT],
    capabilities: [Capabilities; TASK_COUNT],
    /// Frames charged to each domain itself (ADR 0095).
    ledger: Ledger,
    /// The frames of each live task's address space, all charged to its
    /// domain.
    task_frames: [u64; TASK_COUNT],
    /// Memory guarantees and limits (ADR 0096).
    quotas: Quotas,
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
    /// guaranteed. The tree may hold those and the `available` frames of the
    /// allocator. The domain supervisor also holds the root's capability.
    pub(super) fn new(program: Program, frames: [Option<u64>; TASK_COUNT], available: u64) -> Self {
        let first: u64 = frames.iter().flatten().sum();
        let mut capacity = first + available;
        if program == Program::Domains {
            capacity = capacity.min(DOMAINS_CAPACITY);
        }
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
            ledger: Ledger::new(),
            task_frames: [0; TASK_COUNT],
            quotas: Quotas::new(capacity, first),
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
    /// changing its capabilities. Only frames that a retired task of the
    /// same domain returned just before are placed without admission.
    pub(super) fn place(&mut self, slot: usize, domain: usize, frames: u64) {
        assert!(self.members[slot].is_none(), "task slot already placed");
        self.members[slot] = Some(domain);
        self.task_frames[slot] = frames;
        self.ledger.charge(domain, frames);
        self.assert_fits();
    }

    /// The frames in use and the unused guarantees fit in the capacity.
    fn assert_fits(&self) {
        assert!(
            self.quotas.fits(&self.tree, &self.ledger, ROOT, 0),
            "domain charges overran the guarantees"
        );
    }

    /// Whether domain slot `domain` may be charged `frames` more frames.
    pub(super) fn admit(&self, domain: usize, frames: u64) -> Result<(), u64> {
        self.quotas
            .admit(&self.tree, &self.ledger, domain, frames)
            .map_err(memory_status)
    }

    /// Move a placed task to `domain` with its charge, and give it a member
    /// capability for that domain in its slot 0.
    fn join(&mut self, slot: usize, domain: Id) {
        assert!(self.tree.is_live(domain));
        let old = self.members[slot].expect("a joining task is placed");
        self.ledger.uncharge(old, self.task_frames[slot]);
        self.ledger.charge(domain.index(), self.task_frames[slot]);
        self.members[slot] = Some(domain.index());
        self.capabilities[slot] = Capabilities::with(Capability {
            domain,
            rights: rights::MEMBER,
        });
    }

    /// Admit and place a new task of `frames` frames in the target domain
    /// of a domain spawn, or else in the domain of task `spawner`, with a
    /// member capability for it.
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
        self.admit(domain, frames)?;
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
        self.ledger.charge(self.domain_of(slot), frames);
        self.assert_fits();
    }

    /// Return frames that task `slot` removed from its address space.
    pub(super) fn shrink(&mut self, slot: usize, frames: u64) {
        self.task_frames[slot] = self.task_frames[slot]
            .checked_sub(frames)
            .expect("a task returned more frames than it held");
        self.ledger.uncharge(self.domain_of(slot), frames);
    }

    /// Charge or return frames that domain slot `domain` owns outside any
    /// address space, such as shared buffers.
    pub(super) fn charge(&mut self, domain: usize, frames: u64) {
        self.ledger.charge(domain, frames);
        self.assert_fits();
    }

    pub(super) fn uncharge(&mut self, domain: usize, frames: u64) {
        self.ledger.uncharge(domain, frames);
    }

    /// Forget a retired task whose address space returned `reclaimed`
    /// frames, which must be exactly what its domain was charged for it.
    pub(super) fn retire(&mut self, slot: usize, reclaimed: u64) {
        let domain = self.domain_of(slot);
        assert_eq!(
            self.task_frames[slot], reclaimed,
            "a task's charge must match the frames it returned"
        );
        self.ledger.uncharge(domain, reclaimed);
        self.task_frames[slot] = 0;
        self.members[slot] = None;
        self.capabilities[slot] = Capabilities::new();
    }

    /// Check that a finished program left nothing charged.
    pub(super) fn assert_empty(&self) {
        assert_eq!(
            self.ledger.total(u32::MAX),
            0,
            "a finished program left frames charged"
        );
    }

    fn tasks_within(&self, runtime_tasks: &[bool; TASK_COUNT], set: u32) -> u64 {
        (0..TASK_COUNT)
            .filter(|&slot| {
                runtime_tasks[slot]
                    && self.members[slot].is_some_and(|domain| set & 1 << domain != 0)
            })
            .count() as u64
    }
}

/// The frames that tasks and buffers in the domain slots of `set` hold,
/// counted from the address spaces and buffers themselves.
fn held_frames(runtime: &Runtime, set: u32) -> u64 {
    let state = &runtime.domains;
    let tasks: u64 = (0..TASK_COUNT)
        .filter(|&slot| state.members[slot].is_some_and(|domain| set & 1 << domain != 0))
        .filter_map(|slot| runtime.tasks[slot].as_ref())
        .map(|task| task.allocated_frames() as u64)
        .sum();
    tasks + super::buffers::charged_pages(runtime, set)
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
            TASK_DOMAIN_MEMORY => memory(index, slot),
            TASK_DOMAIN_CONFIGURE => configure(&mut serial, index, slot, argument, length),
            TASK_DOMAIN_QUOTAS => quotas(index, slot),
            _ => query(index, slot),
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

fn create(serial: &mut Serial, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    let (new_slot, id, parent) = with_runtime_mut(|runtime| {
        let state = &mut runtime.domains;
        let parent = state.capabilities[index]
            .check(&state.tree, slot, rights::CREATE)
            .map_err(status)?
            .domain;
        let id = state.tree.create(parent).map_err(|_| TASK_BUSY)?;
        state.quotas.adopt(&state.tree, id.index());
        match state.capabilities[index].insert(
            &state.tree,
            Capability {
                domain: id,
                rights: rights::ALL,
            },
        ) {
            Ok(new_slot) => Ok((new_slot, id, parent)),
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
        let tasks = state.tasks_within(&live_tasks(runtime), set);
        Ok((
            tasks,
            u64::from(set.count_ones()) | u64::from(capability.rights) << 8,
        ))
    })
}

/// The frames charged to the domain in `slot` with its subtree, and to the
/// domain itself. The ledger must match the frames actually held.
fn memory(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let capability = state.capabilities[index]
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let set = state
            .tree
            .subtree(capability.domain)
            .expect("a checked domain is live");
        let charged = state.ledger.total(set);
        assert_eq!(
            charged,
            held_frames(runtime, set),
            "the domain ledger must match the frames held"
        );
        Ok((charged, state.ledger.own(capability.domain.index())))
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
        let removed = match state.tree.destroy(capability.domain) {
            Ok(removed) => removed,
            Err(Error::Permanent) => return Err(TASK_DENIED),
            Err(Error::Stale | Error::Full) => return Err(TASK_NOT_FOUND),
        };
        state.capabilities[index].remove(slot);
        let frames = state.ledger.total(removed);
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
    // Teardown returned every frame the removed domains were charged.
    with_runtime(|runtime| {
        assert_eq!(
            runtime.domains.ledger.total(removed),
            0,
            "a destroyed domain kept frames"
        );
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

fn memory_status(error: MemoryError) -> u64 {
    match error {
        MemoryError::Invalid => TASK_BAD_ARGUMENT,
        MemoryError::Limit => TASK_OVER_LIMIT,
        MemoryError::Unavailable => TASK_NO_MEMORY,
        MemoryError::Overcommit => TASK_OVERCOMMIT,
    }
}

/// Set the memory guarantee and limit of the domain in `slot`. A task
/// cannot configure the root, the system domain or a domain it runs in.
fn configure(
    serial: &mut Serial,
    index: usize,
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
        state
            .quotas
            .configure(&state.tree, &state.ledger, domain, guarantee, limit)
            .map_err(memory_status)?;
        Ok(domain)
    });
    let refused = match domain {
        Ok(domain) => {
            writeln!(
                serial,
                "Domain configure: id={domain} guarantee={guarantee} limit={limit}"
            )
            .unwrap();
            return Ok((0, 0));
        }
        Err(status) => status,
    };
    if matches!(refused, TASK_OVERCOMMIT | TASK_BAD_ARGUMENT) {
        writeln!(
            serial,
            "Domain configure refused: guarantee={guarantee} limit={limit} status={refused}"
        )
        .unwrap();
    }
    Err(refused)
}

/// The memory guarantee and limit of the domain in `slot`.
fn quotas(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| {
        let state = &runtime.domains;
        let domain = state.capabilities[index]
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?
            .domain
            .index();
        Ok((state.quotas.guarantee(domain), state.quotas.limit(domain)))
    })
}

const _: () = assert!(MAX_DOMAINS <= 32, "domain sets are 32-bit masks");
