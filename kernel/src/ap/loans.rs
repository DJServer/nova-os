//! Ordinary tasks lent to application processors for their user time.
//!
//! The BSP runtime lends a runnable ordinary task to an idle AP for one
//! slice. The AP runs the task in ring three until its first entry to ring
//! zero: its local timer, an interrupt, a fault or a system call. It then
//! may renew an uncapped entitled task on a timer (ADR 0164). Otherwise
//! it returns the task to the runtime as runnable. A system call or fault has
//! not been served: the AP moves RIP back to the instruction that raised it,
//! so that the BSP executes it again when it next runs the task and serves
//! it exactly as before. See ADR 0112.
//!
//! The AP serves some system calls itself under the kernel lock (ADR 0113):
//! a mailbox send or receive continues the slice. A permitted yield only
//! updates the local context and ends the slice without the call lock.
//! Ordinary mailbox transfers use the table lock. If a runtime call
//! queues behind a recalling holder it defers the same ticket until
//! settlement, after publishing the unserved call to the BSP.
//!
//! Each AP has a fixed ring of independently revocable records.
//! Only its owner can start a slice. The runtime may reclaim a stopped
//! record without waiting for the rest of the ring.
//!
//! - `FREE`: the holder of the kernel lock.
//! - `OFFERED`: published to the AP, which claims it by moving it to
//!   `RUNNING`. The lock holder may cancel an offer by moving it back to
//!   `FREE`.
//! - `RUNNING`: the AP.
//! - `RESIDENT`: the AP may claim it again, or the runtime may reclaim it.
//! - `RETURNED`: published back. The lock holder takes it by moving it to
//!   `FREE`.
//! - `PARKED`: the task waits on a mailbox and no CPU runs it. A sender that
//!   holds the mailbox endpoint moves it to `ANSWERING`, or the lock holder
//!   reclaims it to `FREE`. Exactly one of them succeeds.
//! - `ANSWERING`: that sender, which queues the task or restores `PARKED`.
//!
//! The runtime takes a returned loan under the kernel lock, either on the AP
//! right after the slice or on the BSP when it recalls the task.

use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering,
        fence,
    },
};

use nova_abi::smp::{AtomicCpuMask, CpuMask, MAX_CPUS};
use nova_hal::x86::{self, UserContext, lapic};

use crate::paging::TaskAddressSpace;

const FREE: u8 = 0;
const OFFERED: u8 = 1;
const RUNNING: u8 = 2;
const RETURNED: u8 = 3;
// Released context in this AP's rotation. Reclaim and redispatch
// compete through the same atomic ownership transition.
const RESIDENT: u8 = 4;
// 5 is QUEUED in the ready queue.
const PARKED: u8 = 6;
#[cfg(feature = "serial-console")]
const ANSWERING: u8 = 7;

/// LAPIC timer ticks of one lent slice: 4 ms at QEMU's 1 GHz APIC clock
/// divided by 16, less than the BSP's 10 ms PIT period.
const SLICE_TICKS: u32 = (nova_abi::time::AP_QUANTUM_US * 1_000 / 16) as u32;

/// The breakpoint trap, raised by INT3 or INT 3.
const BREAKPOINT: u64 = 3;
/// The one-byte INT3 instruction.
const INT3: u8 = 0xcc;
/// INT imm8 is two bytes; the system-call vectors have no other encoding.
const INT_IMM8_LENGTH: u64 = 2;

struct Loan {
    state: AtomicU8,
    #[cfg(feature = "lock-profile")]
    arrival: AtomicU8,
    /// The lent task's slot in the runtime.
    slot: UnsafeCell<usize>,
    /// The lent task's address space, live in the runtime while lent.
    space: UnsafeCell<*const TaskAddressSpace>,
    context: UnsafeCell<MaybeUninit<UserContext>>,
    /// The vector that ended the slice.
    stop: UnsafeCell<u64>,
    /// Whether the slice ended at a call or fault left to the BSP.
    restart: UnsafeCell<bool>,
    /// Raised by the lock holder that waits in [`recall`] for the slice to
    /// end, so that the AP does not wait for the lock that holder keeps.
    wanted: AtomicBool,
    // Published by the runtime with OFFERED and immutable while RUNNING.
    allows_yield: AtomicBool,
    domains: AtomicBool,
    // The owning AP resets this on dispatch and checks it on timer entry.
    yielded: AtomicBool,
    renewals: AtomicU8,
    // Published with OFFERED. Only the runtime owner reserves and
    // clears the grant, including cancelled offers and in-place exit.
    grant: AtomicU64,
    payer: AtomicU16,
    // The mailbox entry of a PARKED task and the AP that parked it. Only
    // the owning AP writes them, before it publishes PARKED.
    entry: AtomicU32,
    parked_on: AtomicU16,
}

// SAFETY: The state field hands the other fields between the kernel lock's
// holder and one AP, with acquire and release ordering at each transfer.
unsafe impl Sync for Loan {}

impl Loan {
    fn refund(&self) {
        let grant = self.grant.swap(0, Ordering::Relaxed);
        crate::cputime::return_slice(self.payer.load(Ordering::Relaxed), grant);
    }

    const fn new() -> Self {
        Self {
            state: AtomicU8::new(FREE),
            #[cfg(feature = "lock-profile")]
            arrival: AtomicU8::new(0),
            slot: UnsafeCell::new(0),
            space: UnsafeCell::new(core::ptr::null()),
            context: UnsafeCell::new(MaybeUninit::uninit()),
            stop: UnsafeCell::new(0),
            restart: UnsafeCell::new(false),
            wanted: AtomicBool::new(false),
            allows_yield: AtomicBool::new(false),
            domains: AtomicBool::new(false),
            yielded: AtomicBool::new(false),
            renewals: AtomicU8::new(0),
            grant: AtomicU64::new(0),
            // FREE has no payer. offer writes the domain before publication.
            payer: AtomicU16::new(0),
            entry: AtomicU32::new(0),
            parked_on: AtomicU16::new(0),
        }
    }
}

pub(crate) const LANES: usize = 8;
pub(crate) const RECORDS: usize = LANES * MAX_CPUS;
const _: () = assert!(RECORDS <= u16::MAX as usize);
pub(super) const BANK_BYTES: usize = size_of::<[Loan; LANES]>();
const _: () = assert!(super::PAGE.is_multiple_of(align_of::<Loan>()));
static BANKS: [AtomicPtr<Loan>; MAX_CPUS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CPUS];
// One past the last slot with a bank. Startup raises it on the BSP before
// that AP can serve loans, and it never falls.
static BANK_END: AtomicUsize = AtomicUsize::new(0);

/// The slots that can hold loans. Scans under the scheduler guard stop
/// here instead of visiting every architectural CPU slot.
pub(crate) fn banks() -> core::ops::Range<usize> {
    0..BANK_END.load(Ordering::Acquire)
}

/// # Safety
/// The BSP exclusively owns BANK_BYTES at this page-aligned address.
/// Every task root shares these writable supervisor pages for the boot.
pub(super) unsafe fn initialize(cpu: usize, base: u64) {
    assert!(BANKS[cpu].load(Ordering::Relaxed).is_null());
    let ptr = base as *mut Loan;
    for lane in 0..LANES {
        // SAFETY: Each distinct element fits inside the unpublished bank.
        unsafe { ptr.add(lane).write(Loan::new()) };
    }
    BANKS[cpu].store(ptr, Ordering::Release);
    BANK_END.fetch_max(cpu + 1, Ordering::Release);
}

mod ready;
pub(super) use ready::initialize as initialize_pool;
pub(crate) use ready::local_work;
pub(crate) use ready::pages;
#[cfg(feature = "serial-console")]
pub(crate) use ready::recall_for_policy;
#[cfg(feature = "serial-console")]
pub(crate) use ready::{answer, local_ipc, park_changes, parked_entry};
pub(crate) use ready::{
    can_admit, has_local, parked_on, publish_local, runs_before, steal_local, stopped,
};

fn record(id: usize) -> &'static Loan {
    if id >= RECORDS {
        return ready::record_for(id - RECORDS);
    }
    let ptr = BANKS[id % MAX_CPUS].load(Ordering::Acquire);
    assert!(!ptr.is_null(), "uninitialized dispatch queue");
    // SAFETY: initialize publishes all lanes together. Banks never move
    // or retire. Loan's ownership protocol protects interior mutation.
    unsafe { &*ptr.add(id / MAX_CPUS) }
}
// One terminal outcome per marked publication: direct entry, AP loop
// entry or recovery before entry (recall, steal or failed validation).
#[cfg(feature = "lock-profile")]
static WAKES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

#[cfg(feature = "lock-profile")]
static ARRIVALS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
#[cfg(feature = "lock-profile")]
static BACKLOG: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

#[cfg(feature = "lock-profile")]
pub(crate) fn mark_arrival(slot: usize, message: bool, backlog: bool) {
    let loan = ready::record_for(slot);
    assert_eq!(loan.state.load(Ordering::Acquire), FREE);
    let flags = 1 | (u8::from(message) << 1) | (u8::from(backlog) << 2);
    assert_eq!(loan.arrival.swap(flags, Ordering::Relaxed), 0);
    count_arrival(flags, 0);
}

#[cfg(feature = "lock-profile")]
fn count_arrival(flags: u8, outcome: usize) {
    for (bit, counters) in [(1, &ARRIVALS), (2, &WAKES), (4, &BACKLOG)] {
        if flags & bit != 0 {
            counters[outcome].fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(feature = "lock-profile")]
fn finish_wake(loan: &Loan, outcome: usize) {
    let flags = loan.arrival.load(Ordering::Relaxed);
    if flags != 0 {
        loan.arrival.store(0, Ordering::Relaxed);
        count_arrival(flags, outcome);
    }
}

static DIRECT: AtomicU64 = AtomicU64::new(0);
static REUSED: AtomicU64 = AtomicU64::new(0);
static TIMER_SWITCHES: AtomicU64 = AtomicU64::new(0);

// Written and read only by this AP with interrupts masked. The index
// is valid from successful claim through departure or in-place exit.
static CURRENT: [AtomicU16; MAX_CPUS] = [const { AtomicU16::new(0) }; MAX_CPUS];

fn active(cpu: usize) -> &'static Loan {
    record(usize::from(CURRENT[cpu].load(Ordering::Relaxed)))
}

pub(crate) fn records(cpu: usize) -> impl Iterator<Item = usize> {
    (0..LANES).map(move |lane| cpu + lane * MAX_CPUS)
}

fn pending(cpu: usize) -> bool {
    if has_local(cpu) {
        return true;
    }
    records(cpu).any(|id| matches!(record(id).state.load(Ordering::Acquire), OFFERED | RESIDENT))
}
static ENABLED: AtomicBool = AtomicBool::new(false);

// Each AP counts its own weighted handoffs. Reset at program quiescence.
#[cfg(feature = "lock-profile")]
static WEIGHTED_LOCAL: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// Counted loans of the current program.
// Only runtime owners publish admissions. The BSP resets the count
// before publishing the next program.
#[cfg(feature = "lock-profile")]
static FIRST_LOCAL: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "lock-profile")]
pub(crate) fn note_first_local() {
    FIRST_LOCAL.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "lock-profile")]
pub(crate) fn first_local() -> u64 {
    FIRST_LOCAL.load(Ordering::Relaxed)
}

static SLICES: AtomicU64 = AtomicU64::new(0);
static CALLS: AtomicU64 = AtomicU64::new(0);
static FAULTS: AtomicU64 = AtomicU64::new(0);
// Only the owning AP records a successful timer renewal. The BSP
// resets aggregate counters between programs when all loans are free.
static LOCAL: AtomicU64 = AtomicU64::new(0);
static RENEWED: AtomicU64 = AtomicU64::new(0);
static PREEMPTED: AtomicU64 = AtomicU64::new(0);
static RECALLED: AtomicU64 = AtomicU64::new(0);
static CANCELLED: AtomicU64 = AtomicU64::new(0);
static SERVED: AtomicU64 = AtomicU64::new(0);
static DEFERRED: AtomicU64 = AtomicU64::new(0);
#[cfg(all(feature = "dispatch-check", feature = "serial-console"))]
pub(crate) fn local_yields() -> u64 {
    LOCAL_YIELDS.load(Ordering::Relaxed)
}

static LOCAL_YIELDS: AtomicU64 = AtomicU64::new(0);
static TRANSFERS: AtomicU64 = AtomicU64::new(0);
static YIELDED: AtomicU64 = AtomicU64::new(0);
static WAITED: AtomicU64 = AtomicU64::new(0);
static EXITED: AtomicU64 = AtomicU64::new(0);
// Subset of unconfirmed waits with a real gate observed during polling.
// Only the BSP increments this subset after seeing ready work.
static READY_IRQS: AtomicU64 = AtomicU64::new(0);
static LATE_IRQS: AtomicU64 = AtomicU64::new(0);
static UNCONFIRMED: AtomicU64 = AtomicU64::new(0);
static IDLED: AtomicU64 = AtomicU64::new(0);
static HEAPS: AtomicU64 = AtomicU64::new(0);
/// Placement counts (ADR 0118).
static PLACED: AtomicU64 = AtomicU64::new(0);
static OWN: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static STOLEN: AtomicU64 = AtomicU64::new(0);
// A local publication may rotate in place many times. A steal ends
// that publication, so it cannot count against shared queue placement.
static LOCAL_PUBLICATIONS: AtomicU64 = AtomicU64::new(0);
static LOCAL_STOLEN: AtomicU64 = AtomicU64::new(0);
static BSP_STOLEN: AtomicU64 = AtomicU64::new(0);
static HANDED: AtomicU64 = AtomicU64::new(0);
/// Object calls served on APs and the object pages they unmapped (ADR 0119).
static OBJECTS: AtomicU64 = AtomicU64::new(0);
static OBJECT_UNMAPS: AtomicU64 = AtomicU64::new(0);
static CPUS: AtomicCpuMask = AtomicCpuMask::new();

/// Lend tasks to APs from now on. The BSP calls this once, after the AP
/// probes, when an AP is ready.
pub(crate) fn enable() {
    BSP_APIC.store(
        nova_hal::x86::local_apic_id().expect("the BSP has a local APIC"),
        Ordering::Relaxed,
    );
    // SAFETY: The BSP runs this in ring zero with interrupts masked, after
    // installing its wake and spurious gates with its descriptor tables.
    unsafe { super::this_apic().enable_bsp_receiver() };
    crate::cpusets::record_bsp();
    ENABLED.store(true, Ordering::Relaxed);
}

/// Whether APs take tasks, after every AP passed the startup checks.
#[cfg(feature = "hardware")]
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Reset the counts at a program start, when no task is lent.
pub(crate) fn reset() {
    ready::reset();
    for counter in &OWN {
        counter.store(0, Ordering::Relaxed);
    }
    #[cfg(feature = "lock-profile")]
    for n in WEIGHTED_LOCAL
        .iter()
        .chain(&WAKES)
        .chain(&ARRIVALS)
        .chain(&BACKLOG)
    {
        n.store(0, Ordering::Relaxed);
    }
    for counter in [
        #[cfg(feature = "lock-profile")]
        &FIRST_LOCAL,
        &SLICES,
        &CALLS,
        &FAULTS,
        &PREEMPTED,
        &LOCAL,
        &RENEWED,
        &RECALLED,
        &CANCELLED,
        &SERVED,
        &DEFERRED,
        &TRANSFERS,
        &DIRECT,
        &REUSED,
        &TIMER_SWITCHES,
        &LOCAL_YIELDS,
        &YIELDED,
        &WAITED,
        &EXITED,
        &IDLED,
        &UNCONFIRMED,
        &READY_IRQS,
        &LATE_IRQS,
        &PIC_SPURIOUS,
        &APIC_SPURIOUS,
        &QUOTA_TICKS,
        &QUOTA_SKIPS,
        &QUOTA_WAKES,
        &IDLE_TICKS,
        &HEAPS,
        &PLACED,
        &STOLEN,
        &LOCAL_PUBLICATIONS,
        &LOCAL_STOLEN,
        &BSP_STOLEN,
        &HANDED,
        &OBJECTS,
        &OBJECT_UNMAPS,
        &BSP_WAKES,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
    let used = CPUS.load(Ordering::Relaxed);
    for cpu in used.iter() {
        CPUS.remove(cpu, Ordering::Relaxed);
    }
    assert!(
        BANKS.iter().enumerate().all(|(cpu, bank)| {
            bank.load(Ordering::Acquire).is_null()
                || records(cpu).all(|id| record(id).state.load(Ordering::Acquire) == FREE)
        }),
        "a loan outlived its program"
    );
}

/// Take an idle AP to lend a task to, if lending is enabled. The caller
/// holds the kernel lock and either offers the AP a task or gives it back.
pub(crate) fn take_idle() -> Option<usize> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    // An AP can announce between checking for an offer and checking
    // again before sleep. Only the kernel lock holder can leave FREE.
    super::queue_probe::IDLE.take_eligible(|&cpu| {
        if has_local(cpu) {
            // A mailbox sender without RUNTIME queued work here and may have
            // missed the announcement this scan just took. It relies on us
            // to wake the AP.
            wake(CpuMask::only(cpu));
            return false;
        }
        records(cpu).all(|id| record(id).state.load(Ordering::Acquire) == FREE)
    })
}

/// The APs announced idle now.
pub(crate) fn idle_cpus() -> CpuMask {
    super::queue_probe::IDLE.cpus()
}

/// The APs that started a lent slice in the current program.
#[cfg(feature = "serial-console")]
pub(crate) fn slice_cpus() -> CpuMask {
    CPUS.load(Ordering::Relaxed)
}

/// Count a task queued on an AP's run queue.
pub(crate) fn note_placed() {
    PLACED.fetch_add(1, Ordering::Relaxed);
}

/// Count a task an AP took from its own run queue.
pub(crate) fn note_own(cpu: usize) {
    OWN[cpu].fetch_add(1, Ordering::Relaxed);
}

/// Count a task an AP stole from another AP's run queue.
pub(crate) fn note_stolen() {
    STOLEN.fetch_add(1, Ordering::Relaxed);
}

/// Count a task the BSP took from an AP's run queue.
#[cfg(feature = "serial-console")]
pub(crate) fn note_bsp_stolen() {
    BSP_STOLEN.fetch_add(1, Ordering::Relaxed);
}

/// Count an ordinary task the BSP stopped running at a tick or yield and
/// placed on an AP.
#[cfg(feature = "serial-console")]
pub(crate) fn note_handed() {
    HANDED.fetch_add(1, Ordering::Relaxed);
}

/// Count object pages that an AP unmapped while it served a call.
#[cfg(feature = "serial-console")]
pub(crate) fn note_object_unmaps(pages: u64) {
    OBJECT_UNMAPS.fetch_add(pages, Ordering::Relaxed);
}

/// Give back an idle AP that got no task.
pub(crate) fn give_back(cpu: usize) {
    super::queue_probe::IDLE.announce(cpu);
    // The AP itself may already sleep. A mailbox sender that queued work
    // while the AP was taken found no announcement and sent no wake.
    if has_local(cpu) && super::queue_probe::IDLE.withdraw(cpu) {
        wake(CpuMask::only(cpu));
    }
}

/// Offer task `slot` with `space` and its saved `context` to AP `cpu`,
/// which [`take_idle`] returned.
///
/// # Safety
/// The caller holds the kernel lock, took the task out of the run queue and
/// keeps its record live until it takes the loan back.
pub(crate) unsafe fn offer(
    cpu: usize,
    slot: usize,
    space: &TaskAddressSpace,
    context: UserContext,
    grant: u64,
    allows_yield: bool,
    domains: bool,
) {
    let loan = record(cpu);
    assert_eq!(loan.state.load(Ordering::Acquire), FREE);
    assert_eq!(loan.grant.load(Ordering::Relaxed), 0);
    loan.yielded.store(false, Ordering::Relaxed);
    loan.domains.store(domains, Ordering::Relaxed);
    loan.allows_yield.store(allows_yield, Ordering::Relaxed);
    loan.grant.store(grant, Ordering::Relaxed);
    loan.payer.store(space.cpu_domain(), Ordering::Relaxed);
    // SAFETY: A free record belongs to the lock holder.
    unsafe {
        loan.stop.get().write(0);
        loan.slot.get().write(slot);
        loan.space.get().write(space);
        loan.context.get().write(MaybeUninit::new(context));
        loan.restart.get().write(false);
    }
    loan.wanted.store(false, Ordering::Relaxed);
    // Sequentially consistent, like the AP's idle announcement and check.
    loan.state.store(OFFERED, Ordering::SeqCst);
}

pub(crate) fn note_late_irq(after_ready: bool) {
    if after_ready {
        READY_IRQS.fetch_add(1, Ordering::Relaxed);
    }
    LATE_IRQS.fetch_add(1, Ordering::Relaxed);
}

/// Count one completed scheduler halt beside lent tasks (ADR 0156).
pub(crate) fn note_idle(before: u64) -> bool {
    // Preserve the raw HLT count for the existing aggregate host gate.
    IDLED.fetch_add(1, Ordering::Relaxed);
    if idle_interrupts() == before {
        UNCONFIRMED.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    true
}

// Only BSP gates increment these counters. The BSP samples with IF clear.
pub(crate) fn idle_interrupts() -> u64 {
    BSP_WAKES
        .load(Ordering::Relaxed)
        .wrapping_add(IDLE_TICKS.load(Ordering::Relaxed))
        .wrapping_add(PIC_SPURIOUS.load(Ordering::Relaxed))
        .wrapping_add(APIC_SPURIOUS.load(Ordering::Relaxed))
}

/// Whether the BSP halts in its idle loop and wants a wake from the AP
/// that changes the runtime next (ADR 0116).
static BSP_IDLE: AtomicBool = AtomicBool::new(false);
/// The BSP's APIC ID, recorded when lending starts.
static BSP_APIC: AtomicU32 = AtomicU32::new(0);
/// PIT ticks and AP wakes that the idle BSP received.
// Only the BSP publishes its reason with interrupts masked. Its own
// interrupt gates classify wakeups against that snapshot.
static QUOTA_ONLY: AtomicBool = AtomicBool::new(false);
// BSP-only count of real PIT returns that needed no shared selection.
static QUOTA_SKIPS: AtomicU64 = AtomicU64::new(0);
static QUOTA_TICKS: AtomicU64 = AtomicU64::new(0);
static QUOTA_WAKES: AtomicU64 = AtomicU64::new(0);
static IDLE_TICKS: AtomicU64 = AtomicU64::new(0);
static BSP_WAKES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn quota_ticks() -> u64 {
    QUOTA_TICKS.load(Ordering::Relaxed)
}

pub(crate) fn note_quota_skip() {
    QUOTA_SKIPS.fetch_add(1, Ordering::Relaxed);
}

/// Mark the BSP idle before its last look at the run queue, or busy again.
/// An AP that changes the runtime after that look sees the mark.
pub(crate) fn set_bsp_idle(idle: bool, lent: bool) {
    QUOTA_ONLY.store(idle && !lent, Ordering::Relaxed);
    BSP_IDLE.store(idle, Ordering::SeqCst);
    fence(Ordering::SeqCst);
}

/// Wake the idle BSP after this AP released the kernel lock, having
/// returned a task or served a call that may have queued one.
pub(crate) fn wake_bsp() {
    fence(Ordering::SeqCst);
    if !BSP_IDLE.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: This AP is in ring zero with interrupts masked, and the BSP
    // installed its wake gate and enabled its receiver before lending.
    unsafe {
        super::this_apic().with_sender(|sender| {
            // A lost wake costs at most one PIT period: the idle BSP checks
            // the runtime again at each tick.
            let _ = sender.wake(BSP_APIC.load(Ordering::Relaxed));
        });
    }
}

/// Count a PIT tick that found the BSP idle.
pub(crate) fn note_idle_tick() {
    if BSP_IDLE.load(Ordering::Relaxed) {
        if QUOTA_ONLY.load(Ordering::Relaxed) {
            QUOTA_TICKS.fetch_add(1, Ordering::Relaxed);
        }
        IDLE_TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

// Neither spurious vector requires EOI. Only count events while
// the BSP is waiting, separately from useful IPIs and PIT ticks.
static PIC_SPURIOUS: AtomicU64 = AtomicU64::new(0);
static APIC_SPURIOUS: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
extern "C" fn nova_idle_pic_spurious() {
    if BSP_IDLE.load(Ordering::Relaxed) {
        PIC_SPURIOUS.fetch_add(1, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
extern "C" fn nova_idle_apic_spurious() {
    if BSP_IDLE.load(Ordering::Relaxed) {
        APIC_SPURIOUS.fetch_add(1, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
extern "C" fn nova_bsp_wake_handler() {
    // SAFETY: Only the BSP has this gate, and its local APIC delivered the
    // wake through the mode every CPU confirmed.
    unsafe { super::this_apic() }.end_of_interrupt();
    if BSP_IDLE.load(Ordering::Relaxed) {
        if QUOTA_ONLY.load(Ordering::Relaxed) {
            QUOTA_WAKES.fetch_add(1, Ordering::Relaxed);
        }
        BSP_WAKES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Wake the APs offered tasks. Call after releasing the kernel lock.
pub(crate) fn wake(cpus: CpuMask) {
    if cpus.is_empty() {
        return;
    }
    // SAFETY: The BSP confirmed its local APIC mode before releasing the
    // APs. Each woken AP announced idleness before it was offered a task.
    unsafe {
        super::this_apic().with_sender(|sender| {
            for cpu in cpus.iter() {
                // An AP that misses the wake still finds its offer at its next
                // pass, and the runtime cancels an offer it needs back.
                let _ = sender.wake(super::apic_id(cpu));
            }
        });
    }
}

/// A task taken back from an AP.
pub(crate) struct Returned {
    pub timer: bool,
    pub yielded: bool,
    pub slot: usize,
    pub context: UserContext,
    /// The task must execute a system call or fault on the BSP before it is
    /// lent again, or an AP could take it back at once, every time.
    pub restart: bool,
    /// The mailbox entry a recalled task still waits on. It has no reply.
    pub waiting: Option<usize>,
}

/// Read a loan record that the caller just moved to `FREE`.
///
/// # Safety
/// The caller's exchange to `FREE` made it the record's owner, and the
/// record held a loan.
unsafe fn returned(loan: &Loan) -> Returned {
    #[cfg(feature = "lock-profile")]
    finish_wake(loan, 3);
    loan.refund();
    // SAFETY: As above. `offer` initialized the context before publishing
    // the loan, and the AP wrote `restart` before returning it; an
    // untouched offer keeps the false that `offer` wrote.
    unsafe {
        Returned {
            timer: loan.stop.get().read() == u64::from(lapic::TIMER_VECTOR),
            yielded: loan.yielded.load(Ordering::Relaxed),
            slot: loan.slot.get().read(),
            context: loan.context.get().read().assume_init(),
            restart: loan.restart.get().read(),
            waiting: None,
        }
    }
}

/// Take back the task lent to AP `cpu`, cancelling the offer if the AP has
/// not started it and otherwise waiting for the slice to end.
///
/// # Safety
/// The caller holds the kernel lock and lent a task to `cpu`.
pub(crate) unsafe fn recall(cpu: usize) -> Returned {
    let loan = record(cpu);
    // A queued AP can publish the unserved call before taking its ticket.
    loan.wanted.store(true, Ordering::Release);
    let mut waiting = None;
    loop {
        if let Some(entry) = ready::unpark(loan) {
            RECALLED.fetch_add(1, Ordering::Relaxed);
            waiting = Some(entry);
            break;
        }
        if cpu >= RECORDS && ready::withdraw(cpu - RECORDS) {
            RECALLED.fetch_add(1, Ordering::Relaxed);
            break;
        }
        if loan
            .state
            .compare_exchange(OFFERED, FREE, Ordering::Acquire, Ordering::Acquire)
            .is_ok()
        {
            CANCELLED.fetch_add(1, Ordering::Relaxed);
            break;
        }
        if reclaim_return(loan) {
            RECALLED.fetch_add(1, Ordering::Relaxed);
            break;
        }
        // The slice ends at the AP's timer at the latest, since the AP
        // defers its runtime ticket when it sees `wanted`.
        core::hint::spin_loop();
    }
    loan.wanted.store(false, Ordering::Relaxed);
    // SAFETY: The exchange to FREE made the lock holder the owner.
    Returned {
        waiting,
        ..unsafe { returned(loan) }
    }
}

/// Take back AP `cpu`'s returned loan, if it has one.
///
/// # Safety
/// The caller holds the kernel lock.
pub(crate) unsafe fn take_returned(cpu: usize) -> Option<Returned> {
    let loan = record(cpu);
    if !reclaim_return(loan) {
        return None;
    }
    // SAFETY: The exchange to FREE made the lock holder the owner.
    Some(unsafe { returned(loan) })
}

fn reclaim_return(loan: &Loan) -> bool {
    let state = loan.state.load(Ordering::Acquire);
    matches!(state, RETURNED | RESIDENT)
        && loan
            .state
            .compare_exchange(state, FREE, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
}

/// Include orphaned offers when a recall took the primary before start.
pub(super) fn offered(cpu: usize) -> bool {
    if has_local(cpu) {
        return true;
    }
    records(cpu).any(|id| record(id).state.load(Ordering::SeqCst) == OFFERED)
}

#[derive(Clone, Copy)]
enum Handoff {
    Switch { reused: bool, timer: bool },
    Relay,
    Remote { timer: bool },
}

/// Start the task offered to this AP, or return false if none is. Returns
/// true without running it if the AP cannot take it.
///
/// # Safety
/// Call on AP `cpu` in ring zero on the bootstrap root `kernel_root` with
/// interrupts masked, after recording `running` for the ring-three entry.
pub(super) unsafe fn start(cpu: usize, kernel_root: u64, lapic: &lapic::LocalApic) -> bool {
    if record(cpu)
        .state
        .compare_exchange(OFFERED, RUNNING, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        if let Some(next) = ready::claim(cpu, None) {
            // SAFETY: The AP removed the task from its queue on the
            // bootstrap stack and owns its RUNNING record.
            return unsafe { run_claimed(cpu, kernel_root, lapic, next, None) };
        }
        return pending(cpu);
    }
    CURRENT[cpu].store(cpu as u16, Ordering::Relaxed);
    // SAFETY: This AP acquired the primary on its bootstrap stack.
    unsafe { run_claimed(cpu, kernel_root, lapic, record(cpu), None) }
}

// Only the serving AP can claim RUNNING. A direct handoff records
// whether the next context was resident and whether a tick ended the last slice.
unsafe fn run_claimed(
    cpu: usize,
    kernel_root: u64,
    lapic: &lapic::LocalApic,
    loan: &Loan,
    handoff: Option<Handoff>,
) -> bool {
    // SAFETY: The AP stays on the bootstrap root. Reloading it drops stale
    // translations of the object page that holds the task's record.
    unsafe { x86::switch_root(kernel_root) };
    // SAFETY: The claim made this AP the owner of the record, and the
    // runtime keeps the task's space live while it is lent. `offer`
    // initialized the context before publishing the loan.
    let (space, context) = unsafe {
        (
            &*loan.space.get().read(),
            loan.context.get().read().assume_init(),
        )
    };
    let local = usize::from(CURRENT[cpu].load(Ordering::Relaxed)) >= RECORDS;
    let policy = local.then(|| crate::cputime::local_policy(space.cpu_domain()));
    if (local || handoff.is_some())
        && (loan.wanted.load(Ordering::Acquire)
            || crate::tasks::guaranteed_work()
            || !crate::cpusets::allows(cpu, space.cpu_domain())
            || space.cpu_entitled()
            || !crate::cputime::can_renew(space.cpu_domain(), true)
            || policy == Some(nova_abi::time::LocalPolicy::Shared))
    {
        give_up(cpu, loan);
        return true;
    }
    if !space.claim_execution(cpu) {
        give_up(cpu, loan);
        return true;
    }
    // The AP's own check of the exclusive CPU sets (ADR 0125).
    crate::cpusets::note_run(cpu, space.cpu_domain());
    if !space.pin_on(cpu) {
        assert!(space.release_execution(cpu));
        give_up(cpu, loan);
        return true;
    }
    if local {
        #[cfg(feature = "lock-profile")]
        if handoff.is_some() && policy == Some(nova_abi::time::LocalPolicy::Weighted) {
            WEIGHTED_LOCAL[cpu].fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "lock-profile")]
        finish_wake(loan, if handoff.is_some() { 1 } else { 2 });
        ready::started(cpu, handoff);
    }
    if let Some(kind) = handoff {
        let (reused, timer) = match kind {
            Handoff::Switch { reused, timer } => (reused, timer),
            Handoff::Remote { timer } => (true, timer),
            Handoff::Relay => (true, false),
        };
        DIRECT.fetch_add(1, Ordering::Relaxed);
        if reused {
            REUSED.fetch_add(1, Ordering::Relaxed);
        }
        if timer {
            TIMER_SWITCHES.fetch_add(1, Ordering::Relaxed);
        }
    }
    SLICES.fetch_add(1, Ordering::Relaxed);
    CPUS.insert(cpu, Ordering::Relaxed);
    loan.renewals.store(0, Ordering::Relaxed);
    lapic.arm_one_shot(crate::cputime::slice_timer(
        loan.grant.load(Ordering::Relaxed),
        super::timer_ticks(SLICE_TICKS),
    ));
    #[cfg(feature = "lock-profile")]
    if handoff.is_some() {
        crate::tasks::attempts::verify(cpu);
    }
    // SAFETY: The pinned root keeps every AP supervisor mapping. This AP's
    // GDT holds the user segments and every AP gate switches to this AP's
    // IST. The ring-three gates save the context and never return here.
    unsafe {
        x86::switch_root(space.root());
        x86::enable_user_floating_point();
        x86::resume_user(&context)
    }
}

/// Return an untouched loan that this AP could not start.
fn give_up(cpu: usize, loan: &Loan) {
    ready::stop(cpu);
    // SAFETY: This AP owns the running record.
    unsafe { loan.stop.get().write(0) };
    loan.state.store(RETURNED, Ordering::Release);
}

/// Save the context of the lent slice that just entered ring zero, set up
/// to execute again a system call or fault that ended it. A call that
/// [`serve_call`] completed is not executed again.
///
/// # Safety
/// Call on AP `cpu` from its ring-three entry for the loan it started, with
/// the task's root still active and interrupts masked.
pub(super) unsafe fn suspend(
    cpu: usize,
    mut context: UserContext,
    vector: u64,
    call: Call,
) -> bool {
    let loan = active(cpu);
    if loan.state.load(Ordering::Relaxed) != RUNNING || !context.is_user() {
        return false;
    }
    // SAFETY: This AP owns the running record and the space stays live.
    let space = unsafe { &*loan.space.get().read() };
    if space.execution_cpu() != Some(cpu) {
        return false;
    }
    if call == Call::Yielded || vector == u64::from(lapic::TIMER_VECTOR) {
        // SAFETY: This AP still owns the running loan and its slot.
        let slot = unsafe { loan.slot.get().read() };
        crate::paging::note_preemption(slot, call != Call::Yielded);
    }
    loan.yielded.store(call == Call::Yielded, Ordering::Relaxed);
    let rip = context.instruction_pointer();
    let restart = match vector {
        // The AP completed the call, which ended the slice.
        _ if call == Call::Yielded => {
            YIELDED.fetch_add(1, Ordering::Relaxed);
            false
        }
        nova_abi::user::EXIT_VECTOR..=nova_abi::user::TASK_CONTROL_VECTOR => {
            CALLS.fetch_add(1, Ordering::Relaxed);
            context.set_instruction_pointer(rip - INT_IMM8_LENGTH);
            true
        }
        BREAKPOINT => {
            FAULTS.fetch_add(1, Ordering::Relaxed);
            // SAFETY: The task's root is active and maps the instruction it
            // just executed, which ends at RIP. No SMAP is enabled.
            let last = unsafe { core::ptr::read_volatile((rip - 1) as *const u8) };
            let length = if last == INT3 { 1 } else { INT_IMM8_LENGTH };
            context.set_instruction_pointer(rip - length);
            true
        }
        // Faults report the faulting instruction, which executes again.
        0..32 => {
            FAULTS.fetch_add(1, Ordering::Relaxed);
            true
        }
        // An interrupt, usually the slice's timer, ends the slice between
        // instructions.
        _ => {
            PREEMPTED.fetch_add(1, Ordering::Relaxed);
            false
        }
    };
    // SAFETY: This AP owns the running record.
    unsafe {
        loan.context.get().write(MaybeUninit::new(context));
        loan.stop.get().write(vector);
        loan.restart.get().write(restart);
    }
    true
}

/// What the AP did with the system call that entered ring zero.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Call {
    /// Not served here: it ends the slice and executes again on the BSP.
    Restart,
    /// Served, and the slice goes on.
    Resume,
    /// A served yield, which ends the slice.
    Yielded,
    /// Finish a trap on the AP kernel stack while the loan remains live.
    #[cfg(feature = "serial-console")]
    KernelStack,
    /// A served mailbox wait, which ends the slice (ADR 0114).
    Waited,
    /// A served exit: the task is retired and the loan consumed (ADR 0120).
    #[cfg_attr(not(feature = "serial-console"), expect(dead_code))]
    Exited,
}

/// Handle a timer renewal or serve a system call from the lent slice,
/// if this AP can. The caller resumes the slice for [`Call::Resume`] and
/// switches to the kernel stack on KernelStack, or suspends the loan.
///
/// # Safety
/// Call on AP `cpu` from its ring-three entry for the loan it started, with
/// the task's root still active and interrupts masked.
pub(super) unsafe fn serve_call(cpu: usize, context: &mut UserContext, vector: u64) -> Call {
    #[cfg(feature = "lock-profile")]
    crate::tasks::attempts::mark(cpu);
    let loan = active(cpu);
    if loan.state.load(Ordering::Relaxed) != RUNNING || !context.is_user() {
        return Call::Restart;
    }
    if vector == u64::from(lapic::TIMER_VECTOR) {
        ready::note_block(cpu, false);
    }
    if vector == u64::from(lapic::TIMER_VECTOR)
        && !pending(cpu)
        && !loan.wanted.load(Ordering::Acquire)
        && loan.grant.load(Ordering::Relaxed) == 0
        && loan.renewals.load(Ordering::Relaxed) < nova_abi::time::MAX_RENEWALS
        && !crate::tasks::guaranteed_work()
    {
        // SAFETY: This AP owns the running loan. Recall cannot reclaim
        // the pinned space until the AP publishes its return.
        let space = unsafe { &*loan.space.get().read() };
        // One extra ordinary slice only on a completely empty run queue.
        // A cap on any ancestor still forces a return to the runtime.
        let local = !space.cpu_entitled();
        if !local || (loan.renewals.load(Ordering::Relaxed) == 0 && crate::tasks::queues_empty()) {
            space.charge_running(cpu);
            if crate::cputime::can_renew(space.cpu_domain(), local)
                && !loan.wanted.load(Ordering::Acquire)
                && !crate::tasks::guaranteed_work()
            {
                // An idle supervisor may be waiting for this loan to return.
                // Preserve the ordinary settlement and wake path in that case.
                if local && (BSP_IDLE.load(Ordering::SeqCst) || !crate::tasks::queues_empty()) {
                    return Call::Restart;
                }
                let counter = if local { &LOCAL } else { &RENEWED };
                counter.fetch_add(1, Ordering::Relaxed);
                loan.renewals.fetch_add(1, Ordering::Relaxed);
                // SAFETY: The interrupt gate on this initialized AP has
                // acknowledged its one-shot timer and still masks IRQs.
                unsafe { super::this_apic() }.arm_one_shot(super::timer_ticks(SLICE_TICKS));
                #[cfg(feature = "lock-profile")]
                crate::tasks::attempts::verify(cpu);
                return Call::Resume;
            }
        }
    }
    #[cfg(feature = "serial-console")]
    if vector == nova_abi::user::EXIT_VECTOR {
        return Call::KernelStack;
    }
    if vector != nova_abi::user::TASK_CONTROL_VECTOR {
        return Call::Restart;
    }
    // The acquire claim in start() covers the per-offer policy. A yield
    // touches only the AP-owned frame. Settlement still charges the slice,
    // queues the task under the runtime lock and wakes the BSP afterwards.
    if context.operation() == nova_abi::user::TASK_YIELD
        && loan.allows_yield.load(Ordering::Relaxed)
    {
        context.set_status(nova_abi::user::TASK_OK);
        context.set_value(0);
        SERVED.fetch_add(1, Ordering::Relaxed);
        // With no replacement, retain the original one-shot deadline.
        // A concurrent arrival can therefore wait only the rest of the
        // slice. No grant, idle supervisor or recall may be bypassed.
        if !pending(cpu)
            && loan.grant.load(Ordering::Relaxed) == 0
            && !loan.wanted.load(Ordering::Acquire)
            && !BSP_IDLE.load(Ordering::SeqCst)
            && crate::tasks::queues_empty()
        {
            // SAFETY: RUNNING keeps the space pinned until this AP departs.
            let space = unsafe { &*loan.space.get().read() };
            space.charge_running(cpu);
            if crate::cputime::can_renew(space.cpu_domain(), true)
                && !loan.wanted.load(Ordering::Acquire)
                && !BSP_IDLE.load(Ordering::SeqCst)
                && crate::tasks::queues_empty()
            {
                LOCAL_YIELDS.fetch_add(1, Ordering::Relaxed);
                #[cfg(feature = "lock-profile")]
                crate::tasks::attempts::verify(cpu);
                return Call::Resume;
            }
        }
        return Call::Yielded;
    }
    #[cfg(feature = "serial-console")]
    {
        // SAFETY: This AP owns the running record and the space stays live.
        let (slot, space) = unsafe { (loan.slot.get().read(), &*loan.space.get().read()) };
        let root = space.root();
        // The task's role is fixed until retirement, which must recall this
        // loan first. Handle rights and record lifetime are checked under its endpoint.
        if loan.domains.load(Ordering::Relaxed)
            && !loan.wanted.load(Ordering::Acquire)
            && crate::tasks::mailboxes::transfer(
                cpu,
                slot,
                context,
                || loan.wanted.load(Ordering::Acquire),
                || {
                    // SAFETY: This AP still pins the active root. The endpoint covers
                    // the mailbox and grant records it reads next.
                    unsafe { crate::paging::refresh_objects(cpu, root) }
                },
            )
        {
            TRANSFERS.fetch_add(1, Ordering::Relaxed);
            SERVED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "lock-profile")]
            crate::tasks::attempts::verify(cpu);
            return Call::Resume;
        }
        Call::KernelStack
    }
    #[cfg(not(feature = "serial-console"))]
    {
        // Console control and lifecycle calls are unavailable in this build.
        // SAFETY: This AP owns the live RUNNING record.
        let (slot, root) = unsafe { (loan.slot.get().read(), (*loan.space.get().read()).root()) };
        serve_runtime(cpu, context, loan, slot, root)
    }
}

/// # Safety
/// Only on this AP's kernel stack after KernelStack, with IF clear and
/// the original task's root pinned and active.
#[cfg(feature = "serial-console")]
pub(super) unsafe fn serve_control(
    cpu: usize,
    kernel_root: u64,
    context: &mut UserContext,
    vector: u64,
    pending: &mut Option<crate::tasks::RecallTicket>,
) -> Call {
    if vector == nova_abi::user::EXIT_VECTOR {
        // SAFETY: The owning AP still holds this live loan on entry.
        return unsafe { serve_exit(cpu, context, pending) };
    }
    assert_eq!(vector, nova_abi::user::TASK_CONTROL_VECTOR);
    let loan = active(cpu);
    // SAFETY: The AP retained its claim across the stack switch.
    let (slot, root) = unsafe { (loan.slot.get().read(), (*loan.space.get().read()).root()) };
    // SAFETY: This is the AP kernel stack, which the bootstrap root maps.
    if let Some(call) = unsafe { ready::wait(cpu, kernel_root, context, loan) } {
        return call;
    }
    serve_runtime(cpu, context, loan, slot, root, pending)
}

fn serve_runtime(
    cpu: usize,
    context: &mut UserContext,
    loan: &Loan,
    slot: usize,
    root: u64,
    #[cfg(feature = "serial-console")] pending: &mut Option<crate::tasks::RecallTicket>,
) -> Call {
    let served = crate::tasks::serve_lent_call(
        cpu,
        #[cfg(feature = "serial-console")]
        pending,
        slot,
        context,
        || loan.wanted.load(Ordering::Acquire),
        // SAFETY: The task's root stays active on this AP, which now holds
        // the kernel lock.
        || unsafe { crate::paging::refresh_objects(cpu, root) },
    );
    match served {
        Some(served) => {
            SERVED.fetch_add(1, Ordering::Relaxed);
            // A send may have answered a waiter the idle BSP can now run.
            wake_bsp();
            match served {
                crate::tasks::Served::Resume => Call::Resume,
                crate::tasks::Served::Heap => {
                    HEAPS.fetch_add(1, Ordering::Relaxed);
                    Call::Resume
                }
                crate::tasks::Served::Object => {
                    OBJECTS.fetch_add(1, Ordering::Relaxed);
                    Call::Resume
                }
                crate::tasks::Served::Wait => {
                    WAITED.fetch_add(1, Ordering::Relaxed);
                    Call::Waited
                }
            }
        }
        None => {
            if loan.wanted.load(Ordering::Relaxed) {
                DEFERRED.fetch_add(1, Ordering::Relaxed);
            }
            Call::Restart
        }
    }
}

/// Retire the lent task whose slice just executed its exit, on this AP
/// (ADR 0120). The runtime leaves the task's root, releases its pin and
/// execution and consumes the loan before it retires the task, so the AP
/// owns nothing of it afterwards. Return [`Call::Restart`] if the runtime
/// leaves the exit to the BSP.
///
/// # Safety
/// As [`serve_call`].
#[cfg(feature = "serial-console")]
unsafe fn serve_exit(
    cpu: usize,
    context: &UserContext,
    pending: &mut Option<crate::tasks::RecallTicket>,
) -> Call {
    let loan = active(cpu);
    // SAFETY: This AP owns the running record and the space stays live
    // until the runtime retires it under the lock.
    let (slot, root) = unsafe { (loan.slot.get().read(), (*loan.space.get().read()).root()) };
    let exited = crate::tasks::serve_lent_exit(
        cpu,
        pending,
        slot,
        context,
        || loan.wanted.load(Ordering::Acquire),
        // SAFETY: The task's root stays active until the runtime leaves it.
        || unsafe { crate::paging::refresh_objects(cpu, root) },
    );
    if !exited {
        if loan.wanted.load(Ordering::Relaxed) {
            DEFERRED.fetch_add(1, Ordering::Relaxed);
        }
        return Call::Restart;
    }
    SERVED.fetch_add(1, Ordering::Relaxed);
    EXITED.fetch_add(1, Ordering::Relaxed);
    // The exit transaction already refilled the AP. The parent can
    // inspect the completion once the guard is gone.
    wake_bsp();
    Call::Exited
}

/// Consume the loan of AP `cpu` at exit or committed wait: the record
/// becomes free without a return (ADR 0120).
///
/// # Safety
/// The caller holds the kernel lock on AP `cpu`, which owns the running
/// record, and the AP left the task's root and released its execution.
#[cfg(feature = "serial-console")]
pub(crate) unsafe fn consume(cpu: usize) {
    let loan = record(cpu);
    assert_eq!(loan.state.load(Ordering::Relaxed), RUNNING);
    loan.wanted.store(false, Ordering::Relaxed);
    loan.refund();
    // A free record belongs to the lock holder, which this AP is.
    loan.state.store(FREE, Ordering::Release);
}

/// Go on with the lent slice after [`serve_call`] served its call. The
/// slice's timer keeps running.
///
/// # Safety
/// As [`serve_call`], which returned [`Call::Resume`] for `context`.
pub(super) unsafe fn resume(context: &UserContext) -> ! {
    // SAFETY: The task's root is still active and pinned on this AP, which
    // still owns its execution. The ring-three gates save the context again.
    unsafe { x86::resume_user(context) }
}

/// End the lent slice after this AP left the task's root, and publish the
/// task back. The AP must not touch the task afterwards: the runtime may
/// take it back and retire it at once.
///
/// # Safety
/// The AP switched back to the bootstrap root after `suspend`, which
/// flushed its translations of the task.
pub(super) unsafe fn depart(cpu: usize, kernel_root: u64) -> bool {
    let loan = active(cpu);
    // SAFETY: This AP owns the running record and the space stays live.
    let space = unsafe { &*loan.space.get().read() };
    // The slice ran to here: a task that this CPU stopped allowing while
    // the slice ran is counted as well (ADR 0125).
    crate::cpusets::note_end(cpu, space.cpu_domain());
    // SAFETY: The caller switched roots and flushed the task's translations.
    if !unsafe { space.unpin_after_switch(cpu) } || !space.release_execution(cpu) {
        return false;
    }
    // SAFETY: suspend wrote the vector before switching roots. The AP
    // still exclusively owns this record until publication below.
    let timer = unsafe { loan.stop.get().read() } == u64::from(lapic::TIMER_VECTOR);
    let payer = space.cpu_domain();
    let current = usize::from(CURRENT[cpu].load(Ordering::Relaxed));
    if current >= RECORDS {
        // SAFETY: This AP still owns the stopped record on its bootstrap
        // stack and has released both the task root and execution claim.
        unsafe { ready::depart(cpu, current, kernel_root, timer) };
        return true;
    }
    let rotate = !crate::tasks::placed_for(cpu) && !BSP_IDLE.load(Ordering::SeqCst);
    let direct = (loan.yielded.load(Ordering::Relaxed) || (timer && rotate))
        && !loan.wanted.load(Ordering::Acquire)
        && loan.grant.load(Ordering::Relaxed) == 0
        && pending(cpu)
        && !crate::tasks::guaranteed_work()
        && !space.cpu_entitled()
        && crate::cputime::can_renew(payer, true);
    loan.state.store(
        if direct && rotate { RESIDENT } else { RETURNED },
        Ordering::Release,
    );
    if direct {
        for distance in 1..LANES {
            let id = (current + distance * MAX_CPUS) % RECORDS;
            let next = record(id);
            let state = next.state.load(Ordering::Acquire);
            // Pre-ranked offers may cross domains once. A repeated turn
            // must compete again if the payer changes or other work arrives.
            let reuse = state == RESIDENT;
            if reuse
                && (!rotate
                    || next.payer.load(Ordering::Relaxed) != payer
                    || crate::tasks::placed_for(cpu)
                    || BSP_IDLE.load(Ordering::SeqCst))
            {
                break;
            }
            if (state == OFFERED || reuse)
                && next
                    .state
                    .compare_exchange(state, RUNNING, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            {
                CURRENT[cpu].store(id as u16, Ordering::Relaxed);
                // SAFETY: The previous claim and pin are gone. This AP
                // acquired the next record on its bootstrap stack with
                // masked IRQs. No prior context is touched again.
                unsafe {
                    run_claimed(
                        cpu,
                        kernel_root,
                        &super::this_apic(),
                        next,
                        Some(Handoff::Switch {
                            reused: reuse,
                            timer,
                        }),
                    )
                };
                break;
            }
        }
    }
    true
}

/// Counted loans of the program that just ended.
#[cfg(feature = "serial-console")]
pub(crate) struct Counts {
    pub slices: u64,
    pub cpus: usize,
    pub calls: u64,
    pub faults: u64,
    pub preempted: u64,
    pub renewed: u64,
    pub local: u64,
    pub recalled: u64,
    pub cancelled: u64,
    pub served: u64,
    pub deferred: u64,
    pub transfers: u64,
    pub policy_recalls: u64,
    #[cfg(feature = "lock-profile")]
    pub weighted_local: u64,
    #[cfg(feature = "lock-profile")]
    pub relays: u64,
    #[cfg(feature = "lock-profile")]
    pub remote: [u64; 2],
    #[cfg(feature = "lock-profile")]
    pub timer_path: [u64; 6],
    #[cfg(feature = "lock-profile")]
    pub mailbox_wakes: [u64; 4],
    #[cfg(feature = "lock-profile")]
    pub admissions: [[u64; 4]; 2],
    pub local_queue: u64,
    pub direct: u64,
    pub reused: u64,
    pub timer_switches: u64,
    pub local_yields: u64,
    pub yielded: u64,
    pub waited: u64,
    pub exited: u64,
    pub idled: u64,
    pub unconfirmed: u64,
    pub ready_irqs: u64,
    pub late_irqs: u64,
    pub quota_ticks: u64,
    pub quota_skips: u64,
    pub quota_wakes: u64,
    pub idle_ticks: u64,
    pub pic_spurious: u64,
    pub apic_spurious: u64,
    pub wakes: u64,
    pub heaps: u64,
    pub placed: u64,
    pub own: u64,
    pub stolen: u64,
    pub local_publications: u64,
    pub local_stolen: u64,
    pub bsp_stolen: u64,
    pub handed: u64,
    pub objects: u64,
    pub object_unmaps: u64,
}

#[cfg(feature = "serial-console")]
pub(crate) fn counts() -> Option<Counts> {
    ENABLED.load(Ordering::Relaxed).then(|| Counts {
        slices: SLICES.load(Ordering::Relaxed),
        cpus: CPUS.load(Ordering::Relaxed).count(),
        calls: CALLS.load(Ordering::Relaxed),
        faults: FAULTS.load(Ordering::Relaxed),
        preempted: PREEMPTED.load(Ordering::Relaxed),
        local: LOCAL.load(Ordering::Relaxed),
        renewed: RENEWED.load(Ordering::Relaxed),
        recalled: RECALLED.load(Ordering::Relaxed),
        cancelled: CANCELLED.load(Ordering::Relaxed),
        served: SERVED.load(Ordering::Relaxed),
        deferred: DEFERRED.load(Ordering::Relaxed),
        policy_recalls: ready::policy_recalls(),
        #[cfg(feature = "lock-profile")]
        weighted_local: WEIGHTED_LOCAL
            .iter()
            .map(|n| n.load(Ordering::Relaxed))
            .sum(),
        #[cfg(feature = "lock-profile")]
        relays: ready::relays(),
        #[cfg(feature = "lock-profile")]
        remote: ready::remote(),
        #[cfg(feature = "lock-profile")]
        timer_path: ready::timer_path(),
        #[cfg(feature = "lock-profile")]
        admissions: [&ARRIVALS, &BACKLOG]
            .map(|row| core::array::from_fn(|i| row[i].load(Ordering::Relaxed))),
        #[cfg(feature = "lock-profile")]
        mailbox_wakes: core::array::from_fn(|i| WAKES[i].load(Ordering::Relaxed)),
        local_queue: ready::switches(),
        direct: DIRECT.load(Ordering::Relaxed),
        reused: REUSED.load(Ordering::Relaxed),
        timer_switches: TIMER_SWITCHES.load(Ordering::Relaxed),
        local_yields: LOCAL_YIELDS.load(Ordering::Relaxed),
        transfers: TRANSFERS.load(Ordering::Relaxed),
        yielded: YIELDED.load(Ordering::Relaxed),
        waited: WAITED.load(Ordering::Relaxed),
        exited: EXITED.load(Ordering::Relaxed),
        unconfirmed: UNCONFIRMED.load(Ordering::Relaxed),
        ready_irqs: READY_IRQS.load(Ordering::Relaxed),
        late_irqs: LATE_IRQS.load(Ordering::Relaxed),
        idled: IDLED.load(Ordering::Relaxed),
        quota_ticks: quota_ticks(),
        quota_skips: QUOTA_SKIPS.load(Ordering::Relaxed),
        quota_wakes: QUOTA_WAKES.load(Ordering::Relaxed),
        pic_spurious: PIC_SPURIOUS.load(Ordering::Relaxed),
        apic_spurious: APIC_SPURIOUS.load(Ordering::Relaxed),
        idle_ticks: IDLE_TICKS.load(Ordering::Relaxed),
        wakes: BSP_WAKES.load(Ordering::Relaxed),
        heaps: HEAPS.load(Ordering::Relaxed),
        placed: PLACED.load(Ordering::Relaxed),
        own: OWN.iter().map(|count| count.load(Ordering::Relaxed)).sum(),
        stolen: STOLEN.load(Ordering::Relaxed),
        local_publications: LOCAL_PUBLICATIONS.load(Ordering::Relaxed),
        local_stolen: LOCAL_STOLEN.load(Ordering::Relaxed),
        bsp_stolen: BSP_STOLEN.load(Ordering::Relaxed),
        handed: HANDED.load(Ordering::Relaxed),
        objects: OBJECTS.load(Ordering::Relaxed),
        object_unmaps: OBJECT_UNMAPS.load(Ordering::Relaxed),
    })
}
