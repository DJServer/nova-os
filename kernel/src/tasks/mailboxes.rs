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
//! The table lock protects its index, mapped records, grants and pending
//! messages. Task transitions and object lifecycle take the runtime first.
//! No table-only path acquires the runtime or waits for a task to return.

#[cfg(feature = "lock-profile")]
use core::sync::atomic::AtomicU64;
use core::{
    fmt::Write,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use nova_abi::{
    PhysicalFrame,
    domains::{Resource, rights},
    user::{
        MAILBOX_RECEIVE, MAILBOX_SEND, TASK_BAD_ARGUMENT, TASK_BUSY, TASK_DENIED, TASK_EMPTY,
        TASK_MAILBOX_CREATE, TASK_MAILBOX_DESTROY, TASK_MAILBOX_GRANT, TASK_MAILBOX_RECEIVE,
        TASK_MAILBOX_SEND, TASK_MAILBOX_WAIT, TASK_MAILBOX_WAIT_QUEUE, TASK_NOT_FOUND, TASK_OK,
    },
};
use nova_hal::{Serial, x86};

use super::{
    Programs, Runtime, authority::Authority, children, domains, next_for_bsp, with_bootstrap,
    with_runtime, with_runtime_mut,
};
use crate::paging;

use super::grants::{Grantee, Grants};
impl Grantee for Grant {
    fn slot(&self) -> usize {
        self.slot
    }
}

// One active program. The runtime owner initializes its empty table before
// publishing the first loan. No task or grant outlives that program.
static TABLE: nova_abi::smp::KernelLock<Mailboxes> =
    nova_abi::smp::KernelLock::new(Mailboxes::new());

// Only TABLE owners change the reply. This flag joins the BSP's
// prepare-to-sleep handshake without taking TABLE inside a queue check.
static REPLY_READY: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "lock-profile")]
static REPLIES: AtomicU64 = AtomicU64::new(0);

pub(super) fn reply_ready() -> bool {
    REPLY_READY.load(Ordering::SeqCst)
}

#[cfg(feature = "lock-profile")]
pub(super) fn replies() -> u64 {
    REPLIES.load(Ordering::Relaxed)
}

/// The supervisor cannot migrate, exit or begin another wait while
/// blocked. Move its committed reply into the scheduler before selection.
pub(super) fn drain_reply(runtime: &mut Runtime) {
    if !reply_ready() {
        return;
    }
    let (entry, value) = locked().take_reply().expect("missing supervisor reply");
    runtime
        .tasks
        .answer(children::PARENT_SLOT, entry, TASK_OK, value);
    #[cfg(feature = "lock-profile")]
    REPLIES.fetch_add(1, Ordering::Relaxed);
}

fn locked() -> nova_abi::smp::KernelGuard<'static, Mailboxes> {
    if super::bsp::local() {
        return TABLE.lock(super::BOOTSTRAP_CPU_SLOT);
    }
    TABLE.lock(
        super::RUNTIME
            .holder()
            .expect("mailbox lifecycle outside runtime"),
    )
}

pub(super) fn reset() {
    let mut table = locked();
    assert!(table.filled.is_empty(), "mailbox survived program teardown");
    assert!(!reply_ready() && table.reply.is_none());
    #[cfg(feature = "lock-profile")]
    REPLIES.store(0, Ordering::Relaxed);
    *table = Mailboxes::new();
}

/// The mailboxes of the running program. An entry is filled while its
/// object page is mapped and holds its record.
struct Mailboxes {
    // One in-flight supervisor wait per program. Store the entry number
    // for task.waiting validation, never dereference a retired mailbox.
    reply: Option<(usize, u64)>,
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
    waiters: nova_abi::ipc::WaitQueue,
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
    fn take_reply(&mut self) -> Option<(usize, u64)> {
        let reply = self.reply.take()?;
        REPLY_READY.store(false, Ordering::SeqCst);
        Some(reply)
    }

    const fn new() -> Self {
        Self {
            reply: None,
            filled: super::objects::Index::new(object_page, nova_abi::objects::Layout::mailboxes),
            next_handle: 1,
            offset: 1,
        }
    }

    fn get(&self, entry: usize) -> Option<&Mailbox> {
        self.filled.contains(entry).then(|| {
            // SAFETY: A filled entry's page is mapped and holds an initialized
            // record that only this table, under TABLE, reaches.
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
pub(super) fn control(
    context: &mut x86::UserContext,
    index: usize,
    caller_root: u64,
    role: Authority,
) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_MAILBOX_CREATE
            | TASK_MAILBOX_GRANT
            | TASK_MAILBOX_SEND
            | TASK_MAILBOX_RECEIVE
            | TASK_MAILBOX_WAIT
            | TASK_MAILBOX_WAIT_QUEUE
            | TASK_MAILBOX_DESTROY
    ) {
        return false;
    }
    let (first, second) = context.arguments();
    let third = context.value();
    let (status, value) = if !role.contains(Authority::DOMAINS) {
        (TASK_DENIED, 0)
    } else {
        if transfer(
            super::BOOTSTRAP_CPU_SLOT,
            index,
            context,
            || false,
            || {
                if super::bsp_objects_stale() {
                    // SAFETY: The validated, pinned BSP root stays active with
                    // IRQs masked. TABLE is held, so no record it covers can
                    // be unmapped after this flush.
                    unsafe { x86::switch_root(caller_root) }
                }
            },
        ) {
            return true;
        }
        match operation {
            TASK_MAILBOX_SEND => with_runtime_mut(|runtime| {
                reported(send(&mut locked(), runtime, index, first, second))
            }),
            TASK_MAILBOX_RECEIVE => {
                with_runtime(|_| reported(receive(&mut locked(), index, first, false)))
            }
            TASK_MAILBOX_WAIT | TASK_MAILBOX_WAIT_QUEUE => {
                let waited = with_runtime_mut(|runtime| {
                    // Drop TABLE before selection can drain a committed reply
                    // or break a wait. Both operations acquire TABLE again.
                    let result = wait(
                        &mut locked(),
                        runtime,
                        index,
                        first,
                        context.operation() == TASK_MAILBOX_WAIT_QUEUE,
                    );
                    match result {
                        Ok(Some(taken)) => Err(reported(Ok(taken))),
                        Err(status) => Err((status, 0)),
                        Ok(None) => {
                            runtime.tasks.park(index, *context);
                            let offered = runtime.tasks.lend();
                            Ok((offered, runtime.take_or_idle()))
                        }
                    }
                });
                match waited {
                    Err(reply) => reply,
                    Ok((offered, decision)) => {
                        crate::ap::loans::wake(offered);
                        *context = next_for_bsp(decision).expect("no task can run");
                        return true;
                    }
                }
            }
            _ => {
                // Record pages are zeroed and scrubbed through the frame
                // window, which only the bootstrap root maps.
                with_bootstrap(caller_root, |runtime| {
                    reported(if operation == TASK_MAILBOX_CREATE {
                        create(&mut locked(), runtime, index, first)
                    } else if operation == TASK_MAILBOX_GRANT {
                        grant(&mut locked(), runtime, index, first, second, third)
                    } else {
                        destroy(&mut locked(), runtime, index, first)
                    })
                })
            }
        }
    };
    context.set_status(status);
    context.set_value(value);
    true
}

/// Try a transfer without task or lifecycle mutations. A miss has no
/// side effects. The runtime path must revalidate the entire operation.
pub(crate) fn transfer(
    cpu: usize,
    caller: usize,
    context: &mut x86::UserContext,
    recalled: impl Fn() -> bool,
    refresh: impl FnOnce(),
) -> bool {
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_MAILBOX_SEND | TASK_MAILBOX_RECEIVE | TASK_MAILBOX_WAIT | TASK_MAILBOX_WAIT_QUEUE
    ) {
        return false;
    }
    // A recalling CPU may already hold both locks. Never queue behind it.
    let mut table = if cpu == super::BOOTSTRAP_CPU_SLOT {
        TABLE.lock(cpu)
    } else {
        loop {
            if let Some(guard) = TABLE.try_lock(cpu) {
                break guard;
            }
            if recalled() {
                return false;
            }
            core::hint::spin_loop();
        }
    };
    refresh();
    let (handle, value) = context.arguments();
    let result = if operation == TASK_MAILBOX_SEND {
        let ap = cpu != super::BOOTSTRAP_CPU_SLOT;
        let empty = table.reply.is_none();
        match post(&mut table, None, ap, caller, handle, value) {
            Ok(None) => return false,
            Ok(Some(sent)) if empty && table.reply.is_some() => {
                let (status, value) = reported(Ok(sent));
                drop(table);
                finish_transfer(context, status, value);
                crate::ap::loans::wake_bsp();
                return true;
            }
            Ok(Some(sent)) => Ok(sent),
            Err(status) => Err(status),
        }
    } else {
        let result = receive(&mut table, caller, handle, operation == TASK_MAILBOX_WAIT);
        if matches!(operation, TASK_MAILBOX_WAIT | TASK_MAILBOX_WAIT_QUEUE)
            && matches!(result, Err(TASK_EMPTY))
        {
            return false;
        }
        result
    };
    let (status, value) = reported(result);
    finish_transfer(context, status, value);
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
            TASK_MAILBOX_SEND => reported(send(&mut locked(), runtime, index, first, second)),
            TASK_MAILBOX_WAIT | TASK_MAILBOX_WAIT_QUEUE => match wait(
                &mut locked(),
                runtime,
                index,
                first,
                context.operation() == TASK_MAILBOX_WAIT_QUEUE,
            ) {
                Ok(Some(taken)) => reported(Ok(taken)),
                Ok(None) => return true,
                Err(status) => (status, 0),
            },
            _ => reported(receive(&mut locked(), index, first, false)),
        }
    };
    finish_transfer(context, status, value);
    false
}

fn finish_transfer(context: &mut x86::UserContext, status: u64, value: u64) {
    #[cfg(feature = "storage-progress")]
    if context.operation() == TASK_MAILBOX_RECEIVE && status == TASK_OK {
        nova_hal::progress::RECEIVES.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    }
    context.set_status(status);
    context.set_value(value);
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
            TASK_MAILBOX_CREATE => create(&mut locked(), runtime, index, first),
            TASK_MAILBOX_GRANT => grant(&mut locked(), runtime, index, first, second, third),
            _ => destroy(&mut locked(), runtime, index, first),
        })
    };
    context.set_status(status);
    context.set_value(value);
}

/// Report a successful operation while the caller still holds the kernel
/// or table lock, so that reports from different CPUs follow the order of the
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

/// Whether sends, receives and waits report each message. Only test images
/// read these lines. One line on a 115200 baud UART takes about 4 ms, more
/// than the transfer it describes.
const LOG_MESSAGES: bool = cfg!(all(
    feature = "smoke",
    not(any(feature = "benchmark", feature = "fixed-work"))
));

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
        if cfg!(feature = "benchmark")
            || (!LOG_MESSAGES && matches!(self, Self::Send { .. } | Self::Receive { .. }))
        {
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
fn create(
    table: &mut Mailboxes,
    runtime: &mut Runtime,
    caller: usize,
    slot: u64,
) -> Result<(u64, Report), u64> {
    let domain = runtime.domains.checked(caller, slot, rights::CREATE)?;
    runtime.domains.admit(Resource::Mailboxes, domain, 1)?;
    runtime.domains.admit(Resource::Frames, domain, 1)?;
    let entry = table.filled.first_empty(0).ok_or(TASK_BUSY)?;
    let handle = table.next_handle;
    let mailbox = Mailbox {
        handle,
        creator: caller,
        domain,
        pending: None,
        waiters: Default::default(),
        // SAFETY: This entry is reserved under the runtime lock. Its previous
        // owner drained all leaves before releasing the record.
        grants: unsafe { Grants::new(object_page(entry), domain) },
    };
    let reused = table.put(&mut runtime.programs, entry, mailbox)?;
    table.next_handle += 1;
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
    table: &mut Mailboxes,
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
    id: u64,
    rights: u64,
) -> Result<(u64, Report), u64> {
    if !(1..=MAILBOX_SEND | MAILBOX_RECEIVE).contains(&rights) {
        return Err(TASK_BAD_ARGUMENT);
    }
    let entry = table.find(handle)?;
    let slot = children::live_slot(runtime, id).ok_or(TASK_NOT_FOUND)?;
    let mailbox = table.get(entry).expect("a found mailbox");
    if mailbox.creator != caller {
        return Err(TASK_DENIED);
    }
    // A task holds one grant of a mailbox.
    if mailbox.rights(slot) != 0 {
        return Err(TASK_BUSY);
    }
    let domain = domains::domain_of(&runtime.tasks, slot);
    runtime.domains.admit(Resource::Grants, domain, 1)?;
    let mailbox = table.get_mut(entry).expect("a found mailbox");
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
    table: &mut Mailboxes,
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
    value: u64,
) -> Result<(u64, Report), u64> {
    Ok(post(table, Some(runtime), false, caller, handle, value)?
        .expect("runtime can deliver to a waiter"))
}

/// None requests a retry with the runtime. Leave the waiter untouched.
fn post(
    table: &mut Mailboxes,
    runtime: Option<&mut Runtime>,
    defer_parent: bool,
    caller: usize,
    handle: u64,
    value: u64,
) -> Result<Option<(u64, Report)>, u64> {
    let entry = table.find(handle)?;
    let mailbox = table.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_SEND == 0 {
        return Err(TASK_DENIED);
    }
    if mailbox.pending.is_some() {
        return Err(TASK_BUSY);
    }
    // A waiter takes the value at once; the mailbox stays empty.
    let delivered = match mailbox.waiters.front() {
        Some(children::PARENT_SLOT)
            if defer_parent && mailbox.waiters.take_sole(children::PARENT_SLOT) =>
        {
            // Consume the waiter exactly once under TABLE. A later send
            // can use pending even before the BSP schedules the receiver.
            assert!(table.reply.replace((entry, value)).is_none());
            REPLY_READY.store(true, Ordering::SeqCst);
            true
        }
        Some(waiter) => {
            let Some(runtime) = runtime else {
                return Ok(None);
            };
            mailbox.waiters.unlink(&mut runtime.tasks, waiter);
            runtime.tasks.answer(waiter, entry, TASK_OK, value);
            true
        }
        None => {
            mailbox.pending = Some(value);
            false
        }
    };
    Ok(Some((
        0,
        Report::Send {
            handle,
            value,
            delivered,
        },
    )))
}

fn receive(
    table: &mut Mailboxes,
    caller: usize,
    handle: u64,
    waiting: bool,
) -> Result<(u64, Report), u64> {
    let entry = table.find(handle)?;
    let mailbox = table.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_RECEIVE == 0 {
        return Err(TASK_DENIED);
    }
    // Reject a second exclusive wait here, after
    // validating rights, without requesting a scheduler transition.
    let value = mailbox.pending.take().ok_or_else(|| {
        if waiting && mailbox.waiters.front().is_some() {
            TASK_BUSY
        } else {
            TASK_EMPTY
        }
    })?;
    Ok((value, Report::Receive { handle, value }))
}

/// Take the pending value of mailbox `handle` for `caller`, or make the
/// caller its waiter while it is empty and return `None`. The caller, which
/// a CPU runs, then stops (ADR 0114).
fn wait(
    table: &mut Mailboxes,
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
    shared: bool,
) -> Result<Option<(u64, Report)>, u64> {
    let entry = table.find(handle)?;
    let mailbox = table.get_mut(entry).expect("a found mailbox");
    if mailbox.rights(caller) & MAILBOX_RECEIVE == 0 {
        return Err(TASK_DENIED);
    }
    if let Some(value) = mailbox.pending.take() {
        return Ok(Some((value, Report::Receive { handle, value })));
    }
    if !mailbox.waiters.register(&mut runtime.tasks, caller, shared) {
        return Err(TASK_BUSY);
    }
    runtime.tasks.wait_on(caller, entry);
    if !LOG_MESSAGES {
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
    let mut table = locked();
    let Some((slot, entry)) = runtime.tasks.first_parked() else {
        return false;
    };
    let mailbox = table.get_mut(entry).expect("a waiter's mailbox");
    mailbox.waiters.unlink(&mut runtime.tasks, slot);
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
    let mut table = locked();
    if slot == children::PARENT_SLOT
        && let Some((waiting, _)) = table.take_reply()
    {
        assert_eq!(waiting, entry);
        return;
    }
    let mailbox = table.get_mut(entry).expect("a waiter's mailbox");
    mailbox.waiters.unlink(&mut runtime.tasks, slot);
}

fn destroy(
    table: &mut Mailboxes,
    runtime: &mut Runtime,
    caller: usize,
    handle: u64,
) -> Result<(u64, Report), u64> {
    let entry = table.find(handle)?;
    if table.get(entry).expect("a found mailbox").creator != caller {
        return Err(TASK_DENIED);
    }
    Ok((0, free(table, runtime, entry)))
}

/// Remove mailbox entry `entry`: end its wait with not found, revoke its
/// grants, return its charges and its record page. Return the report of the
/// destroy. The caller runs under the bootstrap root.
fn free(table: &mut Mailboxes, runtime: &mut Runtime, entry: usize) -> Report {
    let mut mailbox = table.take(&mut runtime.programs, entry);
    let ended = mailbox.waiters.front().is_some();
    while let Some(waiter) = mailbox.waiters.front() {
        mailbox.waiters.unlink(&mut runtime.tasks, waiter);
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
        ended,
    }
}

/// Drop the mailboxes and grants of a task that just retired, under the
/// bootstrap root.
pub(super) fn retire(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    let mut table = locked();
    for group in table.filled.groups() {
        for entry in table.filled.group(group) {
            let Some(mailbox) = table.get_mut(entry) else {
                continue;
            };
            let handle = mailbox.handle;
            if mailbox.creator == slot {
                free(&mut table, runtime, entry).write(serial);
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

// The BSP destroys at most one table per domain operation. Hold only
// the report values on its stack, never a pointer to a retired page.
#[derive(Clone, Copy)]
struct Removed {
    handle: u64,
    revoked: u16,
    ended: bool,
}

pub(super) struct Removals {
    rows: [Removed; nova_abi::objects::MAX_MAILBOXES],
    len: usize,
}

impl Removals {
    pub(super) const fn new() -> Self {
        Self {
            rows: [Removed {
                handle: 0,
                revoked: 0,
                ended: false,
            }; nova_abi::objects::MAX_MAILBOXES],
            len: 0,
        }
    }

    pub(super) fn write(&self, serial: &mut Serial) {
        for &Removed {
            handle,
            revoked,
            ended,
        } in &self.rows[..self.len]
        {
            Report::Destroy {
                handle,
                revoked: usize::from(revoked),
                ended,
            }
            .write(serial);
        }
    }
}

/// Remove the mailboxes of the destroyed domains under both guards.
/// No caller can see partial revocation while the BSP releases frames.
pub(super) fn destroy_removed(runtime: &mut Runtime, reports: &mut Removals) {
    let mut table = locked();
    for group in table.filled.groups() {
        for entry in table.filled.group(group) {
            let Some(mailbox) = table.get(entry) else {
                continue;
            };
            if runtime.domains.removed(mailbox.domain) {
                let Report::Destroy {
                    handle,
                    revoked,
                    ended,
                } = free(&mut table, runtime, entry)
                else {
                    unreachable!("free always reports destruction")
                };
                reports.rows[reports.len] = Removed {
                    handle,
                    revoked: u16::try_from(revoked).expect("one grant per task"),
                    ended,
                };
                reports.len += 1;
            }
        }
    }
}

/// The mailboxes, each with its record frame, charged to the domain slots
/// that `inside` accepts.
pub(super) fn charged_mailboxes(_runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    let table = locked();
    table
        .iter()
        .filter(|mailbox| inside(mailbox.domain))
        .count() as u64
}

/// The mailbox grants charged to the domain slots that `inside` accepts.
pub(super) fn charged_grants(_runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    let table = locked();
    table
        .iter()
        .flat_map(|mailbox| mailbox.grants.iter())
        .filter(|grant| inside(grant.domain))
        .count() as u64
}

pub(super) fn charged_pages(_runtime: &Runtime, inside: impl Fn(usize) -> bool) -> u64 {
    let table = locked();
    table
        .iter()
        .filter(|m| inside(m.domain))
        .map(|m| 1 + m.grants.pages())
        .sum()
}
