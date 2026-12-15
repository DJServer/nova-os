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
//! A task with the receive right may wait on an empty mailbox. A send then
//! hands its value to the waiter instead of the mailbox, and the mailbox's
//! end answers the wait with not found. The waiter's record keeps it off
//! the run queues meanwhile (ADR 0114).
//!
//! Each record lives in its own page of kernel object memory. The BSP owns
//! the records as part of the runtime and changes them only in task gates
//! with interrupts masked.

use core::{fmt::Write, ptr};
use nova_abi::{
    PhysicalFrame,
    domains::{Resource, rights},
    user::{
        MAILBOX_RECEIVE, MAILBOX_SEND, TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_EMPTY,
        TASK_MAILBOX_CREATE, TASK_MAILBOX_DESTROY, TASK_MAILBOX_GRANT, TASK_MAILBOX_RECEIVE,
        TASK_MAILBOX_SEND, TASK_MAILBOX_WAIT, TASK_NOT_FOUND, TASK_OK,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Programs, Runtime, authority::Authority, children, domains, enter_bootstrap_root, next_for_bsp,
    switch_tracked_root, switch_user_frame, with_runtime, with_runtime_mut,
};
use crate::paging;

use super::grants::{Grantee, Grants};
impl Grantee for Grant {
    fn slot(&self) -> usize {
        self.slot
    }
}

/// The mailboxes of the running program. An entry is filled while its
/// object page is mapped and holds its record.
pub(super) struct Mailboxes {
    filled: super::objects::Index,
    /// The handle of the next mailbox. Handles are never reused, so a
    /// handle of a destroyed mailbox stays unknown.
    next_handle: u64,
    /// Offset of the latest contiguous allocation run. A hint only.
    offset: u64,
}

/// A mailbox's page of kernel object memory: the frame that backs it, owned
/// by the page itself, and the record.
struct Page {
    frame: PhysicalFrame,
    mailbox: Mailbox,
}

const _: () = assert!(size_of::<Page>() <= super::objects::RECORD_BYTES);

struct Mailbox {
    handle: u64,
    /// The creator's task slot, which holds every right.
    creator: usize,
    /// The domain slot charged for the mailbox and its record.
    domain: usize,
    pending: Option<u64>,
    /// The task slot that waits on the empty mailbox (ADR 0114).
    waiter: Option<usize>,
    grants: Grants<Grant>,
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
        self.grants.get(slot).map_or(0, |grant| grant.rights)
    }
}

fn object_page(entry: usize) -> usize {
    crate::paging::object_layout()
        .mailbox_page(entry)
        .expect("a mailbox entry has an object page")
}

fn page(entry: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging::object_address(object_page(entry)) as usize)
}

impl Mailboxes {
    pub(super) const fn new() -> Self {
        Self {
            filled: super::objects::Index::new(object_page, nova_abi::objects::Layout::mailboxes),
            next_handle: 1,
            offset: 1,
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
        // Check the stored handle even on a hit. Reuse can break the
        // arithmetic relation, in which case older records remain valid.
        if let Some(entry) = handle
            .checked_sub(self.offset)
            .and_then(|n| usize::try_from(n).ok())
            && self
                .get(entry)
                .is_some_and(|mailbox| mailbox.handle == handle)
        {
            return Ok(entry);
        }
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
        // SAFETY: The runtime just mapped this record. Page excludes the
        // index tail and removal precedes unmap under the same lock.
        let inserted = unsafe { self.filled.fill(entry) };
        assert!(inserted, "mailbox entry already filled");
        self.offset = mailbox.handle - entry as u64;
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
            | TASK_MAILBOX_WAIT
            | TASK_MAILBOX_DESTROY
    ) {
        return false;
    }
    let (first, second) = context.arguments();
    let third = context.value();
    let (status, value) =
        if !with_runtime(|runtime| runtime.authority(index).contains(Authority::DOMAINS)) {
            (TASK_DENIED, 0)
        } else {
            match operation {
                TASK_MAILBOX_SEND => {
                    with_runtime_mut(|runtime| reported(send(runtime, index, first, second)))
                }
                TASK_MAILBOX_RECEIVE => {
                    with_runtime_mut(|runtime| reported(receive(runtime, index, first)))
                }
                TASK_MAILBOX_WAIT => {
                    let waited = with_runtime_mut(|runtime| match wait(runtime, index, first) {
                        Ok(Some(taken)) => Err(reported(Ok(taken))),
                        Err(status) => Err((status, 0)),
                        Ok(None) => {
                            runtime.tasks.park(index, *context);
                            Ok(runtime.tasks.lend())
                        }
                    });
                    match waited {
                        Err(reply) => reply,
                        Ok(offered) => {
                            crate::ap::loans::wake(offered);
                            // The waiter itself can be answered, so some task
                            // always runs next.
                            let (slot, root, next) = next_for_bsp().expect("no task can run");
                            switch_user_frame(context, slot, root, next);
                            return true;
                        }
                    }
                }
                _ => {
                    // Record pages are zeroed and scrubbed through the frame
                    // window, which only the bootstrap root maps.
                    enter_bootstrap_root();
                    let result = with_runtime_mut(|runtime| {
                        reported(if operation == TASK_MAILBOX_CREATE {
                            create(runtime, index, first)
                        } else if operation == TASK_MAILBOX_GRANT {
                            grant(runtime, index, first, second, third)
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

/// Serve a mailbox send, receive or wait of task `index` from its lent
/// slice on an AP, which holds the kernel lock (ADR 0113). None touches the
/// frame window or the caller's memory. Return true if the task now waits:
/// its slice ends, and the answer sets its status and value (ADR 0114).
pub(super) fn serve(runtime: &mut Runtime, context: &mut x86::UserContext, index: usize) -> bool {
    let (first, second) = context.arguments();
    let (status, value) = if !runtime.authority(index).contains(Authority::DOMAINS) {
        (TASK_DENIED, 0)
    } else {
        match context.operation() {
            TASK_MAILBOX_SEND => reported(send(runtime, index, first, second)),
            TASK_MAILBOX_WAIT => match wait(runtime, index, first) {
                Ok(Some(taken)) => reported(Ok(taken)),
                Ok(None) => return true,
                Err(status) => (status, 0),
            },
            _ => reported(receive(runtime, index, first)),
        }
    };
    #[cfg(feature = "storage-progress")]
    if context.operation() == TASK_MAILBOX_RECEIVE && status == TASK_OK {
        nova_hal::progress::RECEIVES.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    }
    context.set_status(status);
    context.set_value(value);
    false
}

/// Serve a mailbox create, grant or destroy of task `index` from its lent
/// slice on an AP, which holds the kernel lock (ADR 0119). A create or
/// destroy runs under the bootstrap root, for the frame window.
pub(super) fn serve_object(runtime: &mut Runtime, context: &mut x86::UserContext, index: usize) {
    let (first, second) = context.arguments();
    let third = context.value();
    let (status, value) = if !runtime.authority(index).contains(Authority::DOMAINS) {
        (TASK_DENIED, 0)
    } else {
        reported(match context.operation() {
            TASK_MAILBOX_CREATE => create(runtime, index, first),
            TASK_MAILBOX_GRANT => grant(runtime, index, first, second, third),
            _ => destroy(runtime, index, first),
        })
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
        /// A waiting task took the value.
        delivered: bool,
    },
    Receive {
        handle: u64,
        value: u64,
    },
    Destroy {
        handle: u64,
        revoked: usize,
        /// The destroy ended a task's wait.
        ended: bool,
    },
}

impl Report {
    fn write(self, serial: &mut Serial) {
        // Exclude per-message UART cost and mailbox payloads in both arms.
        if cfg!(feature = "benchmark") {
            return;
        }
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
            Self::Send {
                handle,
                value,
                delivered,
            } => {
                writeln!(serial, "Mailbox send: handle={handle} value={value}").unwrap();
                if delivered {
                    writeln!(serial, "Mailbox receive: handle={handle} value={value}").unwrap();
                }
                Ok(())
            }
            Self::Receive { handle, value } => {
                writeln!(serial, "Mailbox receive: handle={handle} value={value}")
            }
            Self::Destroy {
                handle,
                revoked,
                ended,
            } => {
                writeln!(serial, "Mailbox destroy: handle={handle} revoked={revoked}").unwrap();
                if ended {
                    writeln!(serial, "Mailbox wait: handle={handle} ended").unwrap();
                }
                Ok(())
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
    let entry = runtime.mailboxes.filled.first_empty(0).ok_or(TASK_BUSY)?;
    let handle = runtime.mailboxes.next_handle;
    let mailbox = Mailbox {
        handle,
        creator: caller,
        domain,
        pending: None,
        waiter: None,
        // SAFETY: This entry is reserved under the runtime lock. Its previous
        // owner drained all leaves before releasing the record.
        grants: unsafe { Grants::new(object_page(entry), domain) },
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
    // A task holds one grant of a mailbox.
    if mailbox.rights(slot) != 0 {
        return Err(TASK_BUSY);
    }
    let domain = domains::domain_of(&runtime.tasks, slot);
    runtime.domains.admit(Resource::Grants, domain, 1)?;
    let mailbox = runtime.mailboxes.get_mut(entry).expect("a found mailbox");
    mailbox.grants.insert(
        Grant {
            slot,
            id,
            rights,
            domain,
        },
        &mut runtime.programs,
        &mut runtime.domains,
        &mut runtime.expected_returned_frames,
    )?;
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
    // A waiter takes the value at once; the mailbox stays empty.
    let delivered = match mailbox.waiter.take() {
        Some(waiter) => {
            runtime.tasks.answer(waiter, entry, TASK_OK, value);
            true
        }
        None => {
            mailbox.pending = Some(value);
            false
        }
    };
    Ok((
        0,
        Report::Send {
            handle,
            value,
            delivered,
        },
    ))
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

/// Take the pending value of mailbox `handle` for `caller`, or make the
/// caller its waiter while it is empty and return `None`. The caller, which
/// a CPU runs, then stops (ADR 0114).
fn wait(runtime: &mut Runtime, caller: usize, handle: u64) -> Result<Option<(u64, Report)>, u64> {
    let entry = runtime.mailboxes.find(handle)?;
    let mailbox = runtime.mailboxes.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_RECEIVE == 0 {
        return Err(TASK_DENIED);
    }
    if let Some(value) = mailbox.pending.take() {
        return Ok(Some((value, Report::Receive { handle, value })));
    }
    if mailbox.waiter.is_some() {
        return Err(TASK_BUSY);
    }
    mailbox.waiter = Some(caller);
    runtime.tasks.wait_on(caller, entry);
    if cfg!(feature = "benchmark") {
        return Ok(None);
    }
    // SAFETY: The caller is in ring zero with interrupts masked, and
    // formatted writes hold COM1's transmit lock on any CPU.
    writeln!(
        unsafe { Serial::use_initialized() },
        "Mailbox wait: handle={handle}"
    )
    .unwrap();
    Ok(None)
}

/// Answer the parked waiter with the lowest slot with empty, for a BSP that
/// has no other task to run: every live task waits, so no send can come.
/// Return whether a waiter was answered.
pub(super) fn break_wait(runtime: &mut Runtime) -> bool {
    let Some((slot, entry)) = runtime.tasks.first_parked() else {
        return false;
    };
    let mailbox = runtime
        .mailboxes
        .get_mut(entry)
        .expect("a waiter's mailbox");
    assert_eq!(
        mailbox.waiter.take(),
        Some(slot),
        "a parked task is not its mailbox's waiter"
    );
    let handle = mailbox.handle;
    runtime.tasks.answer(slot, entry, TASK_EMPTY, 0);
    // SAFETY: As in `wait`.
    writeln!(
        unsafe { Serial::use_initialized() },
        "Mailbox wait: handle={handle} empty"
    )
    .unwrap();
    true
}

/// Forget task `slot`, which retires, as the waiter of mailbox entry
/// `entry`.
pub(super) fn forget_waiter(runtime: &mut Runtime, entry: usize, slot: usize) {
    let mailbox = runtime
        .mailboxes
        .get_mut(entry)
        .expect("a waiter's mailbox");
    assert_eq!(
        mailbox.waiter.take(),
        Some(slot),
        "a retired task did not wait here"
    );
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
    Ok((0, free(runtime, entry)))
}

/// Remove mailbox entry `entry`: end its wait with not found, revoke its
/// grants, return its charges and its record page. Return the report of the
/// destroy. The caller runs under the bootstrap root.
fn free(runtime: &mut Runtime, entry: usize) -> Report {
    let mut mailbox = runtime.mailboxes.take(&mut runtime.programs, entry);
    if let Some(waiter) = mailbox.waiter {
        runtime.tasks.answer(waiter, entry, TASK_NOT_FOUND, 0);
    }
    let mut revoked = 0;
    while let Some(grant) = mailbox
        .grants
        .pop(&mut runtime.programs, &mut runtime.domains)
    {
        runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
        revoked += 1;
    }
    runtime
        .domains
        .uncharge(Resource::Mailboxes, mailbox.domain, 1);
    runtime
        .domains
        .uncharge(Resource::Frames, mailbox.domain, 1);
    Report::Destroy {
        handle: mailbox.handle,
        revoked,
        ended: mailbox.waiter.is_some(),
    }
}

/// Drop the mailboxes and grants of a task that just retired, under the
/// bootstrap root.
pub(super) fn retire(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    for group in runtime.mailboxes.filled.groups() {
        for entry in runtime.mailboxes.filled.group(group) {
            let Some(mailbox) = runtime.mailboxes.get_mut(entry) else {
                continue;
            };
            let handle = mailbox.handle;
            if mailbox.creator == slot {
                free(runtime, entry).write(serial);
            } else if let Some(grant) =
                mailbox
                    .grants
                    .remove(slot, &mut runtime.programs, &mut runtime.domains)
            {
                runtime.domains.uncharge(Resource::Grants, grant.domain, 1);
                writeln!(serial, "Mailbox release: handle={handle} id={}", grant.id).unwrap();
            }
        }
    }
}

/// Remove the mailboxes of domains that a destroy just removed, after their
/// tasks were cancelled, under the bootstrap root. Return how many went.
pub(super) fn destroy_removed(runtime: &mut Runtime, serial: &mut Serial) -> usize {
    let mut removed = 0;
    for group in runtime.mailboxes.filled.groups() {
        for entry in runtime.mailboxes.filled.group(group) {
            let Some(mailbox) = runtime.mailboxes.get(entry) else {
                continue;
            };
            if runtime.domains.removed(mailbox.domain) {
                free(runtime, entry).write(serial);
                removed += 1;
            }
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
        .flat_map(|mailbox| mailbox.grants.iter())
        .filter(|grant| inside(grant.domain))
        .count() as u64
}

pub(super) fn charged_pages(runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    runtime
        .mailboxes
        .iter()
        .filter(|m| inside(m.domain))
        .map(|m| 1 + m.grants.pages())
        .sum()
}
