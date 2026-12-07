//! Resource domains of the running program (ADR 0094).
//!
//! The runtime owns one domain tree for the life of a boot-console program.
//! The program's first task belongs to the system domain, and every child
//! joins its spawner's domain unless it is spawned into another one. Each
//! task names domains only through its own capability slots. The BSP owns
//! this state with the rest of the runtime and changes it only in task gates
//! with interrupts masked.

use core::fmt::Write;

use nova_abi::{
    domains::{
        Capabilities, Capability, CapabilityError, Domains, Error, Id, MAX_DOMAINS, ROOT, SYSTEM,
        rights,
    },
    user::{
        TASK_BUSY, TASK_DENIED, TASK_DOMAIN_CREATE, TASK_DOMAIN_DESTROY, TASK_DOMAIN_QUERY,
        TASK_DOMAIN_SPAWN, TASK_NOT_FOUND, TASK_OK,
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
}

impl State {
    /// The tree of a new program, whose first task joins the system domain.
    /// The domain supervisor also holds the root's capability.
    pub(super) fn new(program: Program) -> Self {
        let tree = Domains::new();
        let mut capabilities = [Capabilities::new(); TASK_COUNT];
        if program == Program::Domains {
            capabilities[children::PARENT_SLOT] = Capabilities::with(Capability {
                domain: tree.id(ROOT).expect("the root is permanent"),
                rights: rights::ALL,
            });
        }
        let mut members = [None; TASK_COUNT];
        members[children::PARENT_SLOT] = Some(SYSTEM);
        Self {
            tree,
            members,
            capabilities,
        }
    }

    /// Place a new task in `domain` with a member capability for it in its
    /// slot 0.
    pub(super) fn join(&mut self, slot: usize, domain: Id) {
        assert!(self.tree.is_live(domain));
        self.members[slot] = Some(domain.index());
        self.capabilities[slot] = Capabilities::with(Capability {
            domain,
            rights: rights::MEMBER,
        });
    }

    /// Place a new task in the domain of task `spawner`.
    pub(super) fn inherit(&mut self, slot: usize, spawner: usize) {
        let domain = self.members[spawner].expect("a live spawner has a domain");
        let id = self.tree.id(domain).expect("a member's domain is live");
        self.join(slot, id);
    }

    /// Forget a retired task.
    pub(super) fn leave(&mut self, slot: usize) {
        self.members[slot] = None;
        self.capabilities[slot] = Capabilities::new();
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
        TASK_DOMAIN_CREATE | TASK_DOMAIN_DESTROY | TASK_DOMAIN_SPAWN | TASK_DOMAIN_QUERY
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
    let id = children::spawn_arguments(serial, caller_root, address, length)?;
    with_runtime_mut(|runtime| {
        let child = children::live_slot(runtime, id).expect("a spawned child is live");
        runtime.domains.join(child, domain);
    });
    writeln!(serial, "Domain spawn: task={id} domain={}", domain.index()).unwrap();
    Ok((id, 0))
}

fn destroy(
    serial: &mut Serial,
    index: usize,
    slot: u64,
    caller_root: u64,
) -> Result<(u64, u64), u64> {
    let (id, removed, victims) = with_runtime_mut(|runtime| {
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
        let live = live_tasks(runtime);
        let state = &runtime.domains;
        let victims: [bool; TASK_COUNT] = core::array::from_fn(|task| {
            live[task] && state.members[task].is_some_and(|domain| removed & 1 << domain != 0)
        });
        Ok((capability.domain, removed, victims))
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
    let domains = removed.count_ones();
    writeln!(
        serial,
        "Domain destroy: id={} domains={domains} tasks={cancelled}",
        id.index()
    )
    .unwrap();
    Ok((cancelled, u64::from(domains)))
}

const _: () = assert!(MAX_DOMAINS <= 32, "domain sets are 32-bit masks");
