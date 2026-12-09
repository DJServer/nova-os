//! Tenant mailboxes of the domain supervisor's tasks.
//!
//! A task creates a mailbox in a domain it holds a create capability for,
//! and that domain is charged one Mailboxes entry and the frame of the
//! mailbox's record page. The creator may send, receive, grant and destroy;
//! it grants send or receive to other tasks by ID, each grant charged to
//! the grantee's domain. A mailbox holds one pending value. It goes when
//! its creator destroys it or retires, or when its domain is destroyed.
//! See ADR 0104.
//!
//! Each record lives in its own page of kernel object memory. The BSP owns
//! the records as part of the runtime and changes them only in task gates
//! with interrupts masked.

use core::{fmt::Write, ptr};
use nova_abi::{
    PhysicalFrame,
    domains::{Resource, rights},
    objects::{self, Filled, MAX_MAILBOXES},
    user::{
        MAILBOX_RECEIVE, MAILBOX_SEND, TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_EMPTY,
        TASK_MAILBOX_CREATE, TASK_MAILBOX_DESTROY, TASK_MAILBOX_GRANT, TASK_MAILBOX_RECEIVE,
        TASK_MAILBOX_SEND, TASK_NOT_FOUND, TASK_OK,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Programs, Runtime, children, domains, enter_bootstrap_root, switch_tracked_root, with_runtime,
    with_runtime_mut,
};
use crate::paging;

/// The most tasks besides its creator that one mailbox may be granted to.
pub(super) const GRANTS: usize = 16;

/// The mailboxes of the running program. An entry is filled while its
/// object page is mapped and holds its record.
pub(super) struct Mailboxes {
    filled: Filled<{ MAX_MAILBOXES / 64 }>,
    /// The handle of the next mailbox. Handles are never reused, so a
    /// handle of a destroyed mailbox stays unknown.
    next_handle: u64,
}

/// A mailbox's page of kernel object memory: the frame that backs it, owned
/// by the page itself, and the record.
struct Page {
    frame: PhysicalFrame,
    mailbox: Mailbox,
}

const _: () = assert!(size_of::<Page>() <= 4096);

#[derive(Clone, Copy)]
struct Mailbox {
    handle: u64,
    /// The creator's task slot, which holds every right.
    creator: usize,
    /// The domain slot charged for the mailbox and its record.
    domain: usize,
    pending: Option<u64>,
    grants: [Option<Grant>; GRANTS],
}

#[derive(Clone, Copy)]
struct Grant {
    /// The grantee's task slot.
    slot: usize,
    id: u64,
    rights: u64,
    /// The domain slot charged for the grant: the grantee's domain when it
    /// was granted.
    domain: usize,
}

impl Mailbox {
    fn rights(&self, slot: usize) -> u64 {
        if slot == self.creator {
            return MAILBOX_SEND | MAILBOX_RECEIVE;
        }
        self.grants
            .iter()
            .flatten()
            .find(|grant| grant.slot == slot)
            .map_or(0, |grant| grant.rights)
    }

    fn take_grant(&mut self, slot: usize) -> Option<Grant> {
        self.grants
            .iter_mut()
            .find(|grant| grant.is_some_and(|grant| grant.slot == slot))?
            .take()
    }
}

fn object_page(entry: usize) -> usize {
    objects::mailbox_page(entry).expect("a mailbox entry has an object page")
}

fn page(entry: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging::object_address(object_page(entry)) as usize)
}

impl Mailboxes {
    pub(super) const fn new() -> Self {
        Self {
            filled: Filled::new(),
            next_handle: 1,
        }
    }

    fn get(&self, entry: usize) -> Option<&Mailbox> {
        self.filled.contains(entry).then(|| {
            // SAFETY: A filled entry's page is mapped and holds an initialized
            // record that only this table, owned by the BSP runtime, reaches.
            unsafe { &(*page(entry)).mailbox }
        })
    }

    fn get_mut(&mut self, entry: usize) -> Option<&mut Mailbox> {
        self.filled.contains(entry).then(|| {
            // SAFETY: As in `get`, and `&mut self` makes this access unique.
            unsafe { &mut (*page(entry)).mailbox }
        })
    }

    fn iter(&self) -> impl Iterator<Item = &Mailbox> + '_ {
        self.filled.iter().filter_map(|entry| self.get(entry))
    }

    fn find(&self, handle: u64) -> Result<usize, u64> {
        self.filled
            .iter()
            .find(|&entry| {
                self.get(entry)
                    .is_some_and(|mailbox| mailbox.handle == handle)
            })
            .ok_or(TASK_NOT_FOUND)
    }

    /// Map the object page of empty entry `entry` and store `mailbox` in
    /// it. Return how many recycled frames the page reused.
    fn put(
        &mut self,
        programs: &mut Programs,
        entry: usize,
        mailbox: Mailbox,
    ) -> Result<usize, u64> {
        let (frame, reused) = super::objects::map(programs, object_page(entry))?;
        assert!(self.filled.fill(entry), "mailbox entry already filled");
        // SAFETY: The page was just mapped for this empty entry and keeps its
        // frame until `take` returns it; Page has no drop glue.
        unsafe { page(entry).write(Page { frame, mailbox }) };
        Ok(reused)
    }

    /// Empty entry `entry`, return its page's frame scrubbed and return its
    /// record.
    fn take(&mut self, programs: &mut Programs, entry: usize) -> Mailbox {
        assert!(self.filled.empty(entry), "mailbox entry is empty");
        // SAFETY: The emptied entry's mapped page holds its record and frame,
        // which are copied out before the page is unmapped, and nothing
        // refers into the page afterwards.
        unsafe {
            let Page { frame, mailbox } = page(entry).read();
            super::objects::unmap(programs, object_page(entry), frame);
            mailbox
        }
    }
}

/// Serve a mailbox operation for task `index` of the running program.
/// Return false for any other operation.
pub(super) fn control(context: &mut x86::UserContext, index: usize, caller_root: u64) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_MAILBOX_CREATE
            | TASK_MAILBOX_GRANT
            | TASK_MAILBOX_SEND
            | TASK_MAILBOX_RECEIVE
            | TASK_MAILBOX_DESTROY
    ) {
        return false;
    }
    let (first, second) = context.arguments();
    let third = context.value();
    let (status, value) = if !with_runtime(|runtime| runtime.program).supervises_domains() {
        (TASK_DENIED, 0)
    } else {
        match operation {
            TASK_MAILBOX_SEND => {
                with_runtime_mut(|runtime| reported(send(runtime, index, first, second)))
            }
            TASK_MAILBOX_RECEIVE => {
                with_runtime_mut(|runtime| reported(receive(runtime, index, first)))
            }
            TASK_MAILBOX_GRANT => {
                with_runtime_mut(|runtime| reported(grant(runtime, index, first, second, third)))
            }
            _ => {
                // Record pages are zeroed and scrubbed through the frame
                // window, which only the bootstrap root maps.
                enter_bootstrap_root();
                let result = with_runtime_mut(|runtime| {
                    reported(if operation == TASK_MAILBOX_CREATE {
                        create(runtime, index, first)
                    } else {
                        destroy(runtime, index, first)
                    })
                });
                switch_tracked_root(caller_root);
                result
            }
        }
    };
    context.set_status(status);
    context.set_value(value);
    true
}

/// Serve a mailbox send or receive of task `index` from its lent slice on
/// an AP, which holds the kernel lock (ADR 0113). Neither touches the frame
/// window or the caller's memory.
pub(super) fn serve(runtime: &mut Runtime, context: &mut x86::UserContext, index: usize) {
    let (first, second) = context.arguments();
    let (status, value) = if !runtime.program.supervises_domains() {
        (TASK_DENIED, 0)
    } else if context.operation() == TASK_MAILBOX_SEND {
        reported(send(runtime, index, first, second))
    } else {
        reported(receive(runtime, index, first))
    };
    context.set_status(status);
    context.set_value(value);
}

/// Report a successful operation while the caller still holds the kernel
/// lock, so that reports from different CPUs follow the order of the
/// operations. Return the call's status and value.
fn reported(result: Result<(u64, Report), u64>) -> (u64, u64) {
    match result {
        Ok((value, report)) => {
            // SAFETY: The caller is in ring zero with interrupts masked, and
            // formatted writes hold COM1's transmit lock on any CPU.
            report.write(&mut unsafe { Serial::use_initialized() });
            (TASK_OK, value)
        }
        Err(status) => (status, 0),
    }
}

/// What a successful operation reports on the serial console.
enum Report {
    Create {
        handle: u64,
        domain: usize,
        reused: usize,
    },
    Grant {
        handle: u64,
        id: u64,
        rights: u64,
    },
    Send {
        handle: u64,
        value: u64,
    },
    Receive {
        handle: u64,
        value: u64,
    },
    Destroy {
        handle: u64,
        revoked: usize,
    },
}

impl Report {
    fn write(self, serial: &mut Serial) {
        match self {
            Self::Create {
                handle,
                domain,
                reused,
            } => writeln!(
                serial,
                "Mailbox create: handle={handle} domain={domain} reused={reused}"
            ),
            Self::Grant { handle, id, rights } => writeln!(
                serial,
                "Mailbox grant: handle={handle} id={id} rights={}",
                match rights {
                    MAILBOX_SEND => "s",
                    MAILBOX_RECEIVE => "r",
                    _ => "sr",
                }
            ),
            Self::Send { handle, value } => {
                writeln!(serial, "Mailbox send: handle={handle} value={value}")
            }
            Self::Receive { handle, value } => {
                writeln!(serial, "Mailbox receive: handle={handle} value={value}")
            }
            Self::Destroy { handle, revoked } => {
                writeln!(serial, "Mailbox destroy: handle={handle} revoked={revoked}")
            }
        }
        .unwrap();
    }
}

/// Create a mailbox in the domain of `caller`'s capability `slot`, which
/// is charged one Mailboxes entry and the record's frame.
fn create(runtime: &mut Runtime, caller: usize, slot: u64) -> Result<(u64, Report), u64> {
    let domain = runtime.domains.checked(caller, slot, rights::CREATE)?;
    runtime.domains.admit(Resource::Mailboxes, domain, 1)?;
    runtime.domains.admit(Resource::Frames, domain, 1)?;
    let entry = runtime.mailboxes.filled.first_empty().ok_or(TASK_BUSY)?;
    let handle = runtime.mailboxes.next_handle;
    let mailbox = Mailbox {
        handle,
        creator: caller,
        domain,
        pending: None,
        grants: [None; GRANTS],
    };
    let reused = runtime
        .mailboxes
        .put(&mut runtime.programs, entry, mailbox)?;
    runtime.mailboxes.next_handle += 1;
    runtime.domains.charge(Resource::Mailboxes, domain, 1);
    runtime.domains.charge(Resource::Frames, domain, 1);
    // Every frame returns to the pool at the end; a reused one was there.
    runtime.expected_returned_frames += 1 - reused;
    Ok((
        handle,
        Report::Create {
            handle,
            domain,
            reused,
        },
    ))
}

/// Grant the live child `id` the `rights` of the mailbox `handle`, which
/// only its creator may do. The grantee's domain is charged one grant.
fn grant(
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
    id: u64,
    rights: u64,
) -> Result<(u64, Report), u64> {
    if !(1..=MAILBOX_SEND | MAILBOX_RECEIVE).contains(&rights) {
        return Err(TASK_BAD_ARGUMENT);
    }
    let entry = runtime.mailboxes.find(handle)?;
    let slot = children::live_slot(runtime, id).ok_or(TASK_NOT_FOUND)?;
    let mailbox = runtime.mailboxes.get(entry).expect("a found mailbox");
    if mailbox.creator != caller {
        return Err(TASK_DENIED);
    }
    // A task holds one grant of a mailbox, and the list has room for more.
    if mailbox.rights(slot) != 0 || mailbox.grants.iter().all(Option::is_some) {
        return Err(TASK_BUSY);
    }
    let domain = domains::domain_of(&runtime.tasks, slot);
    runtime.domains.admit(Resource::Grants, domain, 1)?;
    let mailbox = runtime.mailboxes.get_mut(entry).expect("a found mailbox");
    *mailbox
        .grants
        .iter_mut()
        .find(|grant| grant.is_none())
        .expect("grant list has room") = Some(Grant {
        slot,
        id,
        rights,
        domain,
    });
    runtime.domains.charge(Resource::Grants, domain, 1);
    Ok((0, Report::Grant { handle, id, rights }))
}

fn send(
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
    value: u64,
) -> Result<(u64, Report), u64> {
    let entry = runtime.mailboxes.find(handle)?;
    let mailbox = runtime.mailboxes.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_SEND == 0 {
        return Err(TASK_DENIED);
    }
    if mailbox.pending.is_some() {
        return Err(TASK_BUSY);
    }
    mailbox.pending = Some(value);
    Ok((0, Report::Send { handle, value }))
}

fn receive(runtime: &mut Runtime, caller: usize, handle: u64) -> Result<(u64, Report), u64> {
    let entry = runtime.mailboxes.find(handle)?;
    let mailbox = runtime.mailboxes.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_RECEIVE == 0 {
        return Err(TASK_DENIED);
    }
    let value = mailbox.pending.take().ok_or(TASK_EMPTY)?;
    Ok((value, Report::Receive { handle, value }))
}

fn destroy(runtime: &mut Runtime, caller: usize, handle: u64) -> Result<(u64, Report), u64> {
    let entry = runtime.mailboxes.find(handle)?;
    if runtime
        .mailboxes
        .get(entry)
        .expect("a found mailbox")
        .creator
        != caller
    {
        return Err(TASK_DENIED);
    }
    let revoked = free(runtime, entry);
    Ok((0, Report::Destroy { handle, revoked }))
}

/// Remove mailbox entry `entry`: revoke its grants, return its charges and
/// its record page. Return the grants revoked. The caller runs under the
/// bootstrap root.
fn free(runtime: &mut Runtime, entry: usize) -> usize {
    let mailbox = runtime.mailboxes.take(&mut runtime.programs, entry);
    let mut revoked = 0;
    for grant in mailbox.grants.iter().flatten() {
        runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
        revoked += 1;
    }
    runtime
        .domains
        .uncharge(Resource::Mailboxes, mailbox.domain, 1);
    runtime
        .domains
        .uncharge(Resource::Frames, mailbox.domain, 1);
    revoked
}

/// Drop the mailboxes and grants of a task that just retired, under the
/// bootstrap root.
pub(super) fn retire(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    for entry in 0..MAX_MAILBOXES {
        let Some(mailbox) = runtime.mailboxes.get_mut(entry) else {
            continue;
        };
        let handle = mailbox.handle;
        if mailbox.creator == slot {
            let revoked = free(runtime, entry);
            Report::Destroy { handle, revoked }.write(serial);
        } else if let Some(grant) = mailbox.take_grant(slot) {
            runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
            writeln!(serial, "Mailbox release: handle={handle} id={}", grant.id).unwrap();
        }
    }
}

/// Remove the mailboxes of domains that a destroy just removed, after their
/// tasks were cancelled, under the bootstrap root. Return how many went.
pub(super) fn destroy_removed(runtime: &mut Runtime, serial: &mut Serial) -> usize {
    let mut removed = 0;
    for entry in 0..MAX_MAILBOXES {
        let Some(mailbox) = runtime.mailboxes.get(entry) else {
            continue;
        };
        if runtime.domains.removed(mailbox.domain) {
            let handle = mailbox.handle;
            let revoked = free(runtime, entry);
            Report::Destroy { handle, revoked }.write(serial);
            removed += 1;
        }
    }
    removed
}

/// The mailboxes, each with its record frame, charged to the domain slots
/// that `inside` accepts.
pub(super) fn charged_mailboxes(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .mailboxes
        .iter()
        .filter(|mailbox| inside(mailbox.domain))
        .count() as u64
}

/// The mailbox grants charged to the domain slots that `inside` accepts.
pub(super) fn charged_grants(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .mailboxes
        .iter()
        .flat_map(|mailbox| mailbox.grants.iter().flatten())
        .filter(|grant| inside(grant.domain))
        .count() as u64
}
