//! Task records: everything the runtime keeps for one task slot (ADR 0103).
//!
//! A record holds the task's address space, its saved context while it is
//! not running, its state as a child of the program's first task and what
//! its domain is charged for it. Slots below `TASK_COUNT` are the fixed
//! slots of every program, and their records live in the runtime. Higher
//! slots, which the domain supervisor's and the desktop's children use, keep their
//! records in kernel object pages charged to the child's domain as one
//! frame. A paged record exists from the child's admission until its parent
//! collects it. The BSP owns every record with the rest of the runtime and
//! changes them only in task gates with interrupts masked.
//!
//! A record's saved context and its place in a run queue change together:
//! a task is runnable exactly when its slot is queued on a CPU's run queue
//! (ADR 0109). Ordinary tasks are queued on the BSP's queue, which the
//! scheduler takes in FIFO order in constant time.
//!
//! A task of a paged slot may also be lent to an AP for its user time. The
//! records keep each loan, take a lent task back before its address space
//! changes or it is taken to run, and queue it again when the AP returns
//! it (ADR 0112).
//!
//! A task may wait on a tenant mailbox. A waiting task is neither runnable
//! nor lent: its record keeps its context parked until a send or the
//! mailbox's end answers the wait. An AP consumes its loan and parks
//! before releasing the same guard that registered the waiter.
//!
//! A task whose domain, or a domain above it, reached its CPU limit for the
//! period is throttled instead of queued: its record keeps its context, off
//! the run queues, until the next period queues it again (ADR 0122).
//!
//! Each CPU has two run queues. A task that is entitled when it is queued,
//! because its domain or one above it has guaranteed CPU time left in the
//! period, joins the guaranteed band, which every CPU takes before the
//! other (ADR 0123). The start of a period moves queued tasks that became
//! entitled again to the guaranteed band.
//!
//! A CPU takes from its ordinary queue the best of the first
//! [`WEIGHT_WINDOW`] tasks: the earliest whose domain used the least spare
//! time for its weight, so that spare time is shared by weight
//! (ADR 0124). Before it takes its own best, a CPU compares the best of
//! up to [`BALANCE_PROBES`] other APs' ordinary queues and steals one that
//! runs before it, so that tasks of one domain gathered on one AP spread.

use nova_abi::{
    objects::MAX_TASKS as MAX_SLOTS,
    smp::{CpuMask, MAX_CPUS, QueueSet},
};
use nova_hal::x86;

use super::TASK_COUNT;
use crate::scheduler_storage::Band;
use crate::{ap::loans, cpusets, cputime::Share, paging::TaskAddressSpace};

#[cfg(feature = "serial-console")]
use core::ptr;
#[cfg(feature = "serial-console")]
use nova_abi::{PhysicalFrame, objects::MAX_TASKS};

/// One task slot's record.
pub(super) struct Task {
    /// The address space while the task is live.
    pub(super) space: Option<TaskAddressSpace>,
    /// The saved context of a task that no CPU runs: one that waits to be
    /// scheduled, whose slot is queued exactly while it is not parked, or
    /// one parked on a mailbox.
    saved: Option<x86::UserContext>,
    /// Bank ID or RECORDS + slot for an AP queue owned by home. A lent task
    /// is neither runnable nor current, and its address space does not
    /// change (ADR 0112).
    lent: Option<u16>,
    /// The AP whose run queue the task joins when it becomes runnable: the
    /// last AP that took it (ADR 0118).
    home: Option<u16>,
    /// The task came back from an AP with a system call or fault to execute
    /// on the BSP, and is not lent again until the BSP took it (ADR 0113).
    restart: bool,
    /// Placement only. The runtime records each consumed AP return once.
    pub(super) restarts: nova_abi::time::RestartHistory,
    /// The task runs only on the BSP although its slot is paged: a desktop
    /// client, as loans serve only the domain supervisor's tasks
    /// (docs/adr/kernel-task-pool.md).
    pub(super) pinned: bool,
    /// What the task may ask of the kernel, fixed when it starts
    /// (docs/adr/kernel-task-authority.md).
    pub(super) authority: super::authority::Authority,
    /// The slot of the task that spawned this one, kept until the parent
    /// collects it; none for a program's starting tasks
    /// (docs/adr/kernel-session-parents.md).
    #[cfg_attr(
        not(feature = "serial-console"),
        expect(dead_code, reason = "Only the serial console's programs spawn")
    )]
    pub(super) parent: Option<usize>,
    /// The tenant mailbox entry the task waits on, until a send or the
    /// mailbox's end answers the wait (ADR 0114).
    waiting: Option<usize>,
    #[cfg(feature = "serial-console")]
    wait_links: nova_abi::ipc::WaitLinks,
    /// The saved context belongs to a task that waits on a mailbox, and its
    /// slot is not queued. A record has room for one saved context only.
    parked: bool,
    /// The saved context belongs to a task whose domain reached its CPU
    /// limit, and its slot is not queued until the next period.
    #[cfg(feature = "benchmark")]
    queued_at: u64,
    throttled: bool,
    // A shared write deferred only until mid-period (ADR 0162).
    io_deferred: bool,
    /// The task's state as a child of the program's first task.
    #[cfg(feature = "serial-console")]
    pub(super) child: super::children::State,
    /// What the task's domain is charged for it.
    #[cfg(feature = "serial-console")]
    pub(super) charge: super::domains::Charge,
    /// The task's open VFS handles (ADR 0128).
    #[cfg(feature = "serial-console")]
    pub(super) vfs: nova_abi::vfs::Row<'static>,
}

impl Task {
    pub(super) const fn new() -> Self {
        Self {
            space: None,
            saved: None,
            lent: None,
            home: None,
            restart: false,
            restarts: nova_abi::time::RestartHistory::new(),
            pinned: false,
            authority: super::authority::Authority::NONE,
            parent: None,
            waiting: None,
            #[cfg(feature = "serial-console")]
            wait_links: nova_abi::ipc::WaitLinks::EMPTY,
            parked: false,
            #[cfg(feature = "benchmark")]
            queued_at: 0,
            throttled: false,
            io_deferred: false,
            #[cfg(feature = "serial-console")]
            child: super::children::State::Empty,
            #[cfg(feature = "serial-console")]
            charge: super::domains::Charge::new(),
            #[cfg(feature = "serial-console")]
            vfs: nova_abi::vfs::Row::new(),
        }
    }

    /// Whether the task waits to be scheduled.
    fn is_runnable(&self) -> bool {
        self.saved.is_some() && !self.parked && !self.throttled
    }

    /// Whether a paged slot's task must run on the BSP all the same.
    fn bound_to_bsp(&self) -> bool {
        self.restart || self.pinned
    }

    /// The task's domain slot for the period counters.
    fn cpu_domain(&self) -> u16 {
        self.space
            .as_ref()
            .map_or(crate::cputime::NO_DOMAIN, TaskAddressSpace::cpu_domain)
    }

    /// Whether the task's domain or one above it has guaranteed CPU time
    /// left this period.
    fn entitled(&self) -> bool {
        self.space
            .as_ref()
            .is_some_and(TaskAddressSpace::cpu_entitled)
    }

    /// Whether the task's domain or one above it reached its CPU limit.
    fn over_cpu_limit(&self) -> bool {
        self.space
            .as_ref()
            .is_some_and(TaskAddressSpace::over_cpu_limit)
    }

    /// Whether nothing remains in the record.
    #[cfg(feature = "serial-console")]
    fn is_empty(&self) -> bool {
        self.space.is_none()
            && self.saved.is_none()
            && self.lent.is_none()
            && self.waiting.is_none()
            && !self.parked
            && !self.throttled
            && matches!(self.child, super::children::State::Empty)
            && self.charge.is_empty()
            && self.vfs.is_empty()
    }
}

/// A paged record's object page: the frame that backs it, owned by the page
/// itself, and the record.
#[cfg(feature = "serial-console")]
struct Page {
    frame: PhysicalFrame,
    task: Task,
}

#[cfg(feature = "serial-console")]
const _: () = assert!(size_of::<Page>() <= super::objects::RECORD_BYTES);
#[cfg(feature = "serial-console")]
const _: () = assert!(TASK_COUNT < MAX_TASKS && MAX_TASKS.is_multiple_of(64));

#[cfg(feature = "serial-console")]
fn object_page(slot: usize) -> usize {
    crate::paging::object_layout()
        .task_page(slot)
        .expect("a task slot has an object page")
}

#[cfg(feature = "serial-console")]
fn page(slot: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(crate::paging::task_record_address(slot) as usize)
}

/// Run queues of the program's task slots, changed under the kernel lock.
/// The BSP's queue holds the tasks bound to it: fixed slots, tasks that
/// must restart a call there, and every task of a program that lends
/// nothing. Each AP's queue holds the ordinary tasks placed on it, which
/// that AP takes and any other AP may steal (ADR 0118).
static READY: QueueSet<Band> = QueueSet::with_links(Band::Ordinary);

/// The guaranteed band of the run queues: entitled tasks, which each CPU
/// takes before those in [`READY`] (ADR 0123). The same rules hold for it,
/// and a slot is queued in at most one of the two.
static GUARANTEED: QueueSet<Band> = QueueSet::with_links(Band::Guaranteed);

/// How many tasks near the head of an ordinary queue a CPU compares by
/// weight (ADR 0124).
const WEIGHT_WINDOW: usize = nova_abi::smp::ORDINARY_WINDOW;

/// How many other APs' ordinary queues a CPU compares before it takes its
/// own best (ADR 0124).
const BALANCE_PROBES: usize = 4;

/// Where the next comparison of other queues starts, so that successive
/// takes probe different APs. Any CPU advances it under the kernel lock;
/// its value only spreads the probes.
static PROBE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The bands in the order CPUs take them.
fn bands() -> [&'static QueueSet<Band>; 2] {
    [&GUARANTEED, &READY]
}

fn queued_share(slot: usize) -> Share {
    crate::cputime::share(crate::paging::queued_domain(slot))
}

/// The CPU whose run queue, in either band, holds `slot`.
fn queue_of(slot: usize) -> Option<usize> {
    bands().iter().find_map(|band| band.queue_of(slot))
}

/// The CPUs whose run queues, in either band, hold a slot.
fn queued_cpus() -> CpuMask {
    let mut cpus = READY.queued_cpus();
    for cpu in GUARANTEED.queued_cpus().iter() {
        cpus.insert(cpu);
    }
    cpus
}

const _: () = assert!(super::TASK_COUNT <= MAX_SLOTS);

// Runtime writers publish pending retries to the BSP timer. Cancellation
// can conservatively leave this set until the next wake scan.
use core::sync::atomic::{AtomicBool, Ordering};
static DEFERRED_WRITES: AtomicBool = AtomicBool::new(false);

pub(super) fn deferred_writes() -> bool {
    DEFERRED_WRITES.load(Ordering::Acquire)
}

pub(super) fn reset_deferred_writes() {
    DEFERRED_WRITES.store(false, Ordering::Release);
}

/// The records of the running program.
pub(super) struct Tasks {
    allows_yield: bool,
    fixed: [Task; TASK_COUNT],
    #[cfg(feature = "period-probe")]
    pub(super) write_deferrals: u64,
    #[cfg(feature = "period-probe")]
    pub(super) early_retries: u64,
    /// Reciprocal slot for each primary or staged loan record.
    loans: [Option<u16>; loans::RECORDS],
    local: [u16; MAX_CPUS],
    /// The paged slots that hold a record.
    #[cfg(feature = "serial-console")]
    paged: super::objects::Index,
}

#[cfg(feature = "serial-console")]
impl nova_abi::ipc::WaitStore for Tasks {
    fn links(&mut self, slot: usize) -> &mut nova_abi::ipc::WaitLinks {
        &mut self.task_mut(slot).wait_links
    }
}

impl Tasks {
    pub(super) const fn new(allows_yield: bool) -> Self {
        Self {
            allows_yield,
            fixed: [const { Task::new() }; TASK_COUNT],
            #[cfg(feature = "period-probe")]
            write_deferrals: 0,
            #[cfg(feature = "period-probe")]
            early_retries: 0,
            loans: [None; loans::RECORDS],
            local: [0; MAX_CPUS],
            #[cfg(feature = "serial-console")]
            paged: super::objects::Index::new(object_page, nova_abi::objects::Layout::tasks),
        }
    }

    /// The record of slot `slot`, if it has one. Fixed slots always do.
    pub(super) fn get(&self, slot: usize) -> Option<&Task> {
        if slot < TASK_COUNT {
            return Some(&self.fixed[slot]);
        }
        #[cfg(feature = "serial-console")]
        if self.paged.contains(slot) {
            // SAFETY: A filled slot's page is mapped and holds an initialized
            // record that only this store, owned by the BSP runtime, reaches.
            return Some(unsafe { &(*page(slot)).task });
        }
        None
    }

    pub(super) fn get_mut(&mut self, slot: usize) -> Option<&mut Task> {
        if slot < TASK_COUNT {
            return Some(&mut self.fixed[slot]);
        }
        #[cfg(feature = "serial-console")]
        if self.paged.contains(slot) {
            // SAFETY: As in `get`, and `&mut self` makes this access unique.
            return Some(unsafe { &mut (*page(slot)).task });
        }
        None
    }

    /// The record of slot `slot`, which must have one.
    pub(super) fn task(&self, slot: usize) -> &Task {
        self.get(slot).expect("missing task record")
    }

    pub(super) fn task_mut(&mut self, slot: usize) -> &mut Task {
        self.get_mut(slot).expect("missing task record")
    }

    /// Take task `slot`'s VFS handles out of its record for one call.
    #[cfg(feature = "serial-console")]
    pub(super) fn take_vfs_row(&mut self, slot: usize) -> nova_abi::vfs::Row<'static> {
        core::mem::take(&mut self.task_mut(slot).vfs)
    }

    /// Return task `slot`'s VFS handles to its record, after closing every
    /// task's data handles if `revoke`.
    #[cfg(feature = "serial-console")]
    pub(super) fn put_vfs_row(
        &mut self,
        slot: usize,
        mut row: nova_abi::vfs::Row<'static>,
        revoke: bool,
    ) {
        if revoke {
            row.revoke_data();
            for other in 0..crate::paging::object_layout().tasks() {
                if let Some(task) = self.get_mut(other) {
                    task.vfs.revoke_data();
                }
            }
        }
        self.task_mut(slot).vfs = row;
    }

    /// Whether any task holds a handle to data node `id`.
    #[cfg(feature = "serial-console")]
    pub(super) fn keeps_data_node(&self, id: u64) -> bool {
        self.slots().any(|slot| {
            self.get(slot)
                .is_some_and(|task| task.vfs.keeps_data_node(id))
        })
    }

    /// The address space of slot `slot`, if the slot has a live task.
    pub(super) fn space(&self, slot: usize) -> Option<&TaskAddressSpace> {
        self.get(slot)?.space.as_ref()
    }

    /// The address space of slot `slot` for a change. A lent task comes back
    /// first and waits runnable, so no AP runs on a root that changes.
    pub(super) fn space_mut(&mut self, slot: usize) -> Option<&mut TaskAddressSpace> {
        if let Some(context) = self.recall(slot) {
            self.set_runnable(slot, context);
        }
        self.get_mut(slot)?.space.as_mut()
    }

    /// The address space of slot `slot`, lent to AP `cpu`, for a change that
    /// AP makes while it serves the task's call. The task stays lent: no
    /// other CPU runs it, and its root is pinned only on that AP (ADR 0117).
    #[cfg(feature = "serial-console")]
    pub(super) fn lent_space_mut(
        &mut self,
        slot: usize,
        cpu: usize,
    ) -> Option<&mut TaskAddressSpace> {
        assert!(
            self.is_lent_to(slot, cpu),
            "an AP changed a task it does not hold"
        );
        self.get_mut(slot)?.space.as_mut()
    }

    /// Every slot that has a record, fixed slots first.
    pub(super) fn slots(&self) -> impl Iterator<Item = usize> + '_ {
        let fixed = 0..TASK_COUNT;
        #[cfg(feature = "serial-console")]
        return fixed.chain(self.paged.iter());
        #[cfg(not(feature = "serial-console"))]
        fixed
    }

    /// Every slot with a live task.
    pub(super) fn live(&self) -> impl Iterator<Item = usize> + '_ {
        self.slots().filter(|&slot| self.space(slot).is_some())
    }

    /// Whether slot `slot` holds a saved context waiting to run.
    pub(super) fn is_runnable(&self, slot: usize) -> bool {
        self.task(slot).is_runnable()
    }

    /// Save `context` for slot `slot` and queue the slot at the tail of the
    /// run queue it is placed on. The slot must not be runnable already.
    pub(super) fn set_runnable(&mut self, slot: usize, context: x86::UserContext) {
        self.place(slot, context, None);
    }

    /// Save `context` for slot `slot` and queue it on the CPU that
    /// [`Self::placement`] chooses, preferring AP `preferred`.
    /// A task over its domain's CPU limit is throttled instead.
    fn place(&mut self, slot: usize, context: x86::UserContext, preferred: Option<usize>) {
        // The period counters charge the task's domain from now on, and its
        // domain chooses its CPUs (ADR 0125).
        #[cfg(feature = "serial-console")]
        {
            let record = self.task(slot);
            if let (Some(domain), Some(space)) = (record.charge.domain, record.space.as_ref()) {
                space.set_domain(domain as u16);
            }
        }
        let cpu = self.placement(slot, preferred);
        let record = self.task_mut(slot);
        assert!(record.saved.is_none(), "task already runnable or parked");
        assert!(record.lent.is_none(), "a lent task was made runnable");
        record.saved = Some(context);
        if record.over_cpu_limit() {
            record.throttled = true;
            crate::cputime::note_throttle();
            #[cfg(feature = "benchmark")]
            super::domain_metrics::throttle(self.cpu_domain(slot));
            return;
        }
        let band = if record.entitled() {
            &GUARANTEED
        } else {
            &READY
        };
        #[cfg(feature = "benchmark")]
        {
            record.queued_at = super::domain_metrics::stamp();
        }
        band.push(cpu, slot);
        if cpu != super::BOOTSTRAP_CPU_SLOT {
            loans::note_placed();
        }
    }

    /// Whether task `slot` runs only on the BSP: a fixed slot, a task that
    /// must restart a call there, or a pinned one.
    fn bound_to_bsp(&self, slot: usize) -> bool {
        slot < TASK_COUNT || self.task(slot).bound_to_bsp()
    }

    /// The CPU whose run queue task `slot` joins (ADR 0118). A task bound to
    /// the BSP joins the BSP's. An ordinary task joins the queue of an AP
    /// that serves loans and may run it (ADR 0125): `preferred`, then its
    /// home, then the AP with the shortest queue. Without such an AP a task
    /// confined to an exclusive set joins the shortest queue of its set,
    /// and another task the BSP's queue, from which the runtime still lends
    /// it.
    fn placement(&self, slot: usize, preferred: Option<usize>) -> usize {
        if !self.lendable() || slot < TASK_COUNT {
            return super::BOOTSTRAP_CPU_SLOT;
        }
        let task = self.task(slot);
        if task.bound_to_bsp() {
            return super::BOOTSTRAP_CPU_SLOT;
        }
        let domain = task.cpu_domain();
        // The AP that just returned the task serves loans, though it is
        // neither idle nor lent while it settles.
        if let Some(cpu) = preferred.filter(|&cpu| cpusets::allows(cpu, domain)) {
            return cpu;
        }
        // Every delivered message takes this path. Ask about the home alone
        // before collecting the set of all serving APs.
        if let Some(cpu) = task.home.map(usize::from).filter(|&cpu| {
            cpu != super::BOOTSTRAP_CPU_SLOT && cpusets::allows(cpu, domain) && self.serves(cpu)
        }) {
            return cpu;
        }
        let serving = cpusets::allowed_among(domain, self.serving());
        let shortest = |cpus: CpuMask| {
            cpus.iter()
                .min_by_key(|&cpu| READY.len(cpu) + GUARANTEED.len(cpu) + self.active_local(cpu))
        };
        shortest(serving)
            .or_else(|| match cpusets::set_of(domain) {
                crate::cputime::NO_DOMAIN => None,
                set => shortest(cpusets::members(set, cpusets::dedicated())),
            })
            .unwrap_or(super::BOOTSTRAP_CPU_SLOT)
    }

    /// Whether task `slot`, if it became runnable now, would join an AP's
    /// run queue.
    #[cfg(feature = "serial-console")]
    pub(super) fn placed_on_ap(&self, slot: usize) -> bool {
        self.placement(slot, None) != super::BOOTSTRAP_CPU_SLOT
    }

    /// Whether any AP's run queue holds a task.
    pub(super) fn placed_work() -> bool {
        let mut cpus = queued_cpus();
        cpus.remove(super::BOOTSTRAP_CPU_SLOT);
        !cpus.is_empty()
    }

    /// Mirror pop_placed's victim set. Always honor our own queue,
    /// including while the dedicated mask and owner are being updated.
    /// This is only an advisory check. Placement and execution validate
    /// ownership separately and policy changes recall affected loans.
    pub(super) fn placement_pressure(cpu: usize) -> nova_abi::smp::ApPlacement {
        let mut candidates = queued_cpus();
        candidates.remove(super::BOOTSTRAP_CPU_SLOT);
        nova_abi::smp::ApPlacement::classify(cpu, candidates, |mask| cpusets::peers(cpu, mask))
    }

    /// Local loans of AP `cpu` that run or wait for that AP. Those parked on
    /// a mailbox need no CPU and must not make it look busy.
    fn active_local(&self, cpu: usize) -> usize {
        usize::from(self.local[cpu].saturating_sub(loans::parked_on(cpu)))
    }

    /// Whether any loan of CPU `cpu` can run: one in its bank, or a local
    /// one that does not wait on a mailbox.
    fn lent_to(&self, cpu: usize) -> bool {
        self.active_local(cpu) != 0 || loans::records(cpu).any(|id| self.loans[id].is_some())
    }

    /// Whether AP `cpu` is a member of [`Self::serving`].
    fn serves(&self, cpu: usize) -> bool {
        self.lent_to(cpu) || loans::idle_cpus().contains(cpu)
    }

    /// The APs that serve loans now: idle ones and those that run a lent
    /// task.
    fn serving(&self) -> CpuMask {
        let mut cpus = loans::idle_cpus();
        for cpu in loans::banks().filter(|&cpu| self.lent_to(cpu)) {
            cpus.insert(cpu);
        }
        cpus.remove(super::BOOTSTRAP_CPU_SLOT);
        cpus
    }

    /// The APs that may join an exclusive CPU set: those that serve loans
    /// now or ran a lent slice in this program, less an observer
    /// (ADR 0125).
    #[cfg(feature = "serial-console")]
    pub(super) fn lending_aps(&self) -> CpuMask {
        let mut cpus = self.serving() | loans::slice_cpus();
        if let Some(observer) = crate::ap::observer::cpu() {
            cpus.remove(observer);
        }
        cpus.remove(super::BOOTSTRAP_CPU_SLOT);
        cpus
    }

    #[cfg(feature = "serial-console")]
    pub(super) fn sole_bsp_ready(&self, slot: usize) -> bool {
        let cpu = super::BOOTSTRAP_CPU_SLOT;
        READY.len(cpu) + GUARANTEED.len(cpu) == 1
            && bands().iter().any(|band| band.queue_of(slot) == Some(cpu))
    }

    /// The current BSP owner must still have a live, unblocked continuation.
    #[cfg(feature = "serial-console")]
    pub(super) fn running_on_bsp(&self, parent: usize) -> bool {
        let cpu = super::BOOTSTRAP_CPU_SLOT;
        let current = self.task(parent);
        current.saved.is_none()
            && current.waiting.is_none()
            && current.lent.is_none()
            && current.space.as_ref().is_some_and(|space| {
                space.execution_cpu() == Some(cpu) && space.resident_cpus().contains(cpu)
            })
    }

    #[cfg(feature = "serial-console")]
    pub(super) fn finish_restart(&mut self, worker: usize) {
        let task = self.task_mut(worker);
        assert!(task.saved.is_none() && task.lent.is_none() && task.restart);
        task.restart = false;
    }

    /// Shared bands only. A detached local worker is not a competitor.
    #[cfg(feature = "serial-console")]
    pub(super) fn bsp_competition() -> nova_abi::smp::BspCompetition {
        use nova_abi::smp::BspCompetition;
        if super::mailboxes::reply_ready() || deferred_writes() {
            return BspCompetition::Shared;
        }
        BspCompetition::classify(
            READY.queued_cpus(),
            super::BOOTSTRAP_CPU_SLOT,
            GUARANTEED.has_work(),
            || !loans::idle_cpus().is_empty(),
        )
    }

    /// Whether the BSP's run queue is empty. Tasks placed on APs wait for
    /// their APs, which wake the idle BSP when they change the runtime.
    pub(super) fn bsp_queue_is_empty() -> bool {
        #[cfg(feature = "serial-console")]
        if super::rotation::active() {
            return false;
        }
        #[cfg(feature = "serial-console")]
        if super::mailboxes::reply_ready() {
            return false;
        }
        !queued_cpus().contains(super::BOOTSTRAP_CPU_SLOT)
    }

    /// Take, for the BSP, a task placed on an AP that no AP took: the BSP
    /// runs it rather than idle (ADR 0120).
    #[cfg(feature = "serial-console")]
    pub(super) fn steal_for_bsp(&mut self) -> Option<(usize, x86::UserContext)> {
        self.take_peer(false)
    }

    /// Only a waiting guarantee can compete with a runnable supervisor.
    #[cfg(feature = "serial-console")]
    pub(super) fn take_peer(&mut self, guaranteed_only: bool) -> Option<(usize, x86::UserContext)> {
        let slot = loop {
            #[cfg(feature = "benchmark")]
            let selecting = super::domain_metrics::stamp();
            // Tasks confined to exclusive sets stay on them (ADR 0125).
            let victims = cpusets::peers(super::BOOTSTRAP_CPU_SLOT, GUARANTEED.queued_cpus());
            let slot = GUARANTEED
                .steal_among(super::BOOTSTRAP_CPU_SLOT, &victims)
                .map(|(slot, _)| slot)
                .or_else(|| {
                    if guaranteed_only {
                        return None;
                    }
                    self.take_ordinary(super::BOOTSTRAP_CPU_SLOT)
                        .map(|(slot, _)| slot)
                })?;
            #[cfg(feature = "benchmark")]
            super::domain_metrics::dequeue(
                self.cpu_domain(slot),
                self.task(slot).queued_at,
                selecting,
            );
            if !self.throttle_queued(slot) {
                break slot;
            }
        };
        let task = self.task_mut(slot);
        task.restart = false;
        let context = task.saved.take().expect("a queued task must be runnable");
        loans::note_bsp_stolen();
        Some((slot, context))
    }

    /// Take slot `slot`'s saved context and remove it from its run queue. A
    /// lent task comes back from its AP first.
    pub(super) fn take_runnable(&mut self, slot: usize) -> Option<x86::UserContext> {
        if let Some(context) = self.recall(slot) {
            self.task_mut(slot).restart = false;
            return Some(context);
        }
        let task = self.get_mut(slot)?;
        task.restart = false;
        // A parked task waits and is not queued.
        if task.parked {
            return None;
        }
        // A throttled task is not queued either.
        if task.throttled {
            task.throttled = false;
            task.io_deferred = false;
            return task.saved.take();
        }
        let context = task.saved.take();
        assert_eq!(
            bands().iter().find_map(|band| band.remove(slot)).is_some(),
            context.is_some(),
            "a runnable task must be queued"
        );
        context
    }

    /// Take the head of the BSP's run queue and its saved context, for the
    /// BSP to run: of the guaranteed band only, if `entitled_only`, and of
    /// the ordinary band only a task that task `against` does not run
    /// before (ADR 0124).
    pub(super) fn pop_runnable(
        &mut self,
        entitled_only: bool,
        against: Option<usize>,
    ) -> Option<(usize, x86::UserContext)> {
        let (slot, context) = self.pop_queued(entitled_only, against)?;
        self.task_mut(slot).restart = false;
        Some((slot, context))
    }

    /// Whether the task the BSP runs as slot `slot` is entitled, so that a
    /// tick hands its CPU only to another entitled task (ADR 0123).
    pub(super) fn is_entitled(&self, slot: usize) -> bool {
        self.task(slot).entitled()
    }

    /// The domain slot of task `slot` for the period counters.
    fn cpu_domain(&self, slot: usize) -> u16 {
        self.get(slot)
            .map_or(crate::cputime::NO_DOMAIN, Task::cpu_domain)
    }

    /// Take from CPU `cpu`'s ordinary queue the best of its first
    /// [`WEIGHT_WINDOW`] tasks by weight, unless task `against` runs before
    /// it (ADR 0124).
    fn pop_ordinary(&self, cpu: usize, against: Option<usize>) -> Option<usize> {
        READY.pop_best_by(
            cpu,
            WEIGHT_WINDOW,
            queued_share,
            Share::runs_before,
            |best| {
                against.is_some_and(|current| {
                    crate::cputime::share(self.cpu_domain(current)).runs_before(best)
                })
            },
        )
    }

    /// Take an ordinary task for CPU `cpu`: the best of its own queue by
    /// weight, unless the best of one of up to [`BALANCE_PROBES`] other
    /// APs' queues runs before it, which it steals instead. With nothing of
    /// its own and nothing among the probes, it steals the head of another
    /// AP's queue (ADR 0124). Return the slot and whether it was stolen.
    fn take_ordinary(&self, cpu: usize) -> Option<(usize, bool)> {
        self.select_ordinary(cpu, false)
    }

    fn select_ordinary(&self, cpu: usize, stage: bool) -> Option<(usize, bool)> {
        let best = |cpu| READY.best_by(cpu, WEIGHT_WINDOW, queued_share, Share::runs_before);
        let own = best(cpu);
        let mut victims = cpusets::peers(cpu, READY.queued_cpus());
        victims.remove(super::BOOTSTRAP_CPU_SLOT);
        victims.remove(cpu);
        let count = victims.count();
        let mut stolen: Option<(usize, Share)> = None;
        if count != 0 {
            let skip = PROBE.fetch_add(1, core::sync::atomic::Ordering::Relaxed) % count;
            let probes = victims
                .iter()
                .skip(skip)
                .chain(victims.iter().take(skip))
                .take(BALANCE_PROBES);
            for victim in probes {
                let Some(candidate) = best(victim) else {
                    continue;
                };
                let beats = stolen
                    .as_ref()
                    .or(own.as_ref())
                    .is_none_or(|(_, best)| candidate.1.runs_before(best));
                if beats {
                    stolen = Some(candidate);
                }
            }
        }
        if !stage {
            // Producers and consumers hold RUNTIME throughout selection, so
            // the winner is still queued and needs no second ranking.
            let is_stolen = stolen.is_some();
            if let Some((slot, _)) = stolen.or(own) {
                READY.remove(slot).expect("selected task disappeared");
                return Some((slot, is_stolen));
            }
            return READY
                .steal_among(cpu, &victims)
                .map(|(slot, _)| (slot, true));
        }
        // Producers and consumers hold RUNTIME throughout selection.
        // Check the weighted winner before unlinking it. An ineligible
        // winner must stay ahead of any eligible but lower-ranked work.
        let is_stolen = stolen.is_some();
        let (slot, _) = stolen.or(own)?;
        let payer = self.cpu_domain(slot);
        if self.bound_to_bsp(slot)
            || !cpusets::allows(cpu, payer)
            || self.task(slot).entitled()
            || !crate::cputime::can_renew(payer, true)
        {
            return None;
        }
        READY.remove(slot).expect("selected task disappeared");
        Some((slot, is_stolen))
    }

    /// Take the head of the BSP's run queue, the guaranteed band first, and
    /// its saved context: of the guaranteed band only, if `entitled_only`,
    /// and of the ordinary band only a task that task `against` does not
    /// run before.
    fn pop_queued(
        &mut self,
        entitled_only: bool,
        against: Option<usize>,
    ) -> Option<(usize, x86::UserContext)> {
        let slot = loop {
            #[cfg(feature = "benchmark")]
            let selecting = super::domain_metrics::stamp();
            let slot = GUARANTEED.pop(super::BOOTSTRAP_CPU_SLOT).or_else(|| {
                (!entitled_only)
                    .then(|| self.pop_ordinary(super::BOOTSTRAP_CPU_SLOT, against))
                    .flatten()
            })?;
            #[cfg(feature = "benchmark")]
            super::domain_metrics::dequeue(
                self.cpu_domain(slot),
                self.task(slot).queued_at,
                selecting,
            );
            if !self.throttle_queued(slot) {
                break slot;
            }
        };
        let context = self
            .task_mut(slot)
            .saved
            .take()
            .expect("a queued task must be runnable");
        Some((slot, context))
    }

    /// Lend runnable tasks of paged slots to idle APs, one each, and return
    /// the APs to wake once the kernel lock is released. Fixed slots, the
    /// program's first tasks, stay on the BSP.
    pub(super) fn lend(&mut self) -> CpuMask {
        let mut offered = CpuMask::EMPTY;
        // Programs without paged slots lend nothing, and keep their queue
        // order untouched.
        if !self.lendable() {
            return offered;
        }
        // An AP with nothing to run is given back once no other AP is
        // offered a task. A shared AP with nothing means none of the other
        // shared ones has anything, but an AP of an exclusive set may
        // (ADR 0125).
        let mut refused = CpuMask::EMPTY;
        while let Some(cpu) = loans::take_idle() {
            if self.lend_to(cpu) {
                offered.insert(cpu);
                continue;
            }
            refused.insert(cpu);
            if cpusets::dedicated().is_empty() {
                break;
            }
        }
        for cpu in refused.iter() {
            loans::give_back(cpu);
        }
        offered
    }

    /// Whether the program has paged slots, whose tasks may be lent.
    fn lendable(&self) -> bool {
        #[cfg(feature = "serial-console")]
        return !super::bsp::local() && !self.paged.is_empty();
        #[cfg(not(feature = "serial-console"))]
        false
    }

    /// Offer AP `cpu`, whose loan record is free, the next lendable task.
    /// Return false if there is none.
    fn lend_to(&mut self, cpu: usize) -> bool {
        let Some((slot, context)) = self
            .pop_placed(cpu)
            .or_else(|| self.pop_lendable(cpu))
            .or_else(|| {
                if loans::has_local(cpu) {
                    return None;
                }
                let id = loans::steal_local(cpu)?;
                Some(self.recall_from(id).expect("a stolen task does not wait"))
            })
        else {
            return false;
        };
        let space = self.space(slot).expect("a runnable task is live");
        let domain = space.cpu_domain();
        let resident = loans::has_local(cpu);
        // Use the same queue on the first dispatch and subsequent turns.
        // A new local queue on an idle AP needs the usual wakeup. Keep
        // claims in transit and pending guarantees on the bank path.
        if !space.cpu_entitled() {
            if (resident || (!Self::guaranteed_work() && space.execution_cpu().is_none()))
                && loans::can_admit(domain, false)
                && !self.bound_to_bsp(slot)
                && cpusets::allows(cpu, domain)
                && crate::cputime::can_renew(domain, true)
            {
                self.publish(cpu, loans::RECORDS + slot, slot, context, 0);
                #[cfg(feature = "lock-profile")]
                if !resident {
                    loans::note_first_local();
                }
                return true;
            }
            if resident && loans::runs_before(cpu, domain) {
                self.place(slot, context, Some(cpu));
                return false;
            }
        }
        let Some(grant) = crate::cputime::reserve_slice(space.cpu_domain()) else {
            // A concurrent execution published its charge since dequeue.
            // The normal placement gate parks this task until rollover.
            self.place(slot, context, Some(cpu));
            return false;
        };
        self.publish(cpu, cpu, slot, context, grant);
        true
    }

    fn publish(
        &mut self,
        owner: usize,
        cpu: usize,
        slot: usize,
        context: x86::UserContext,
        grant: u64,
    ) {
        let space = self.space(slot).expect("a scheduled task is live");
        // SAFETY: The caller holds the kernel lock. The task left the run
        // queue, and its record stays live until `recall` or `settle_loan`
        // takes it back: retirement and every change of its space recall it
        // first.
        unsafe {
            loans::offer(
                cpu,
                slot,
                space,
                context,
                grant,
                self.allows_yield,
                self.task(slot)
                    .authority
                    .contains(super::authority::Authority::DOMAINS),
            )
        };
        let task = self.task_mut(slot);
        task.lent = Some(cpu as u16);
        task.home = Some(owner as u16);
        if cpu < loans::RECORDS {
            self.loans[cpu] = Some(slot as u16);
        } else {
            assert_eq!(cpu, loans::RECORDS + slot);
            self.local[owner] += 1;
            loans::publish_local(owner, slot);
        }
    }

    /// Take the head of AP `cpu`'s own run queue, or steal the head of
    /// another AP's, in the guaranteed band and then in the other. The
    /// BSP's queue holds only tasks bound to it, apart from those placed
    /// while no AP served loans, which [`Self::pop_lendable`] takes.
    fn pop_placed(&mut self, cpu: usize) -> Option<(usize, x86::UserContext)> {
        let slot = loop {
            #[cfg(feature = "benchmark")]
            let selecting = super::domain_metrics::stamp();
            let guaranteed = match GUARANTEED.pop(cpu) {
                Some(slot) => {
                    loans::note_own(cpu);
                    Some(slot)
                }
                None => {
                    let mut victims = cpusets::peers(cpu, GUARANTEED.queued_cpus());
                    victims.remove(super::BOOTSTRAP_CPU_SLOT);
                    GUARANTEED.steal_among(cpu, &victims).map(|(slot, _)| {
                        loans::note_stolen();
                        slot
                    })
                }
            };
            let slot = guaranteed.or_else(|| {
                let (slot, stolen) = self.take_ordinary(cpu)?;
                if stolen {
                    loans::note_stolen();
                } else {
                    loans::note_own(cpu);
                }
                Some(slot)
            })?;
            #[cfg(feature = "benchmark")]
            super::domain_metrics::dequeue(
                self.cpu_domain(slot),
                self.task(slot).queued_at,
                selecting,
            );
            if !self.throttle_queued(slot) {
                break slot;
            }
        };
        let context = self
            .task_mut(slot)
            .saved
            .take()
            .expect("a queued task must be runnable");
        Some((slot, context))
    }

    /// Throttle slot `slot`, just taken off a run queue, if its domain
    /// reached its CPU limit while it waited there. Return whether it did.
    fn throttle_queued(&mut self, slot: usize) -> bool {
        let task = self.task_mut(slot);
        if !task.over_cpu_limit() {
            return false;
        }
        task.throttled = true;
        crate::cputime::note_throttle();
        #[cfg(feature = "benchmark")]
        super::domain_metrics::throttle(self.cpu_domain(slot));
        true
    }

    /// Keep `context`, rewound to repeat its call, for slot `slot`, which
    /// the BSP runs, until mid-period for a deferred write or the next
    /// period for a hard admission refusal.
    #[cfg(feature = "serial-console")]
    pub(super) fn throttle_io(&mut self, slot: usize, context: x86::UserContext, deferred: bool) {
        if deferred {
            DEFERRED_WRITES.store(true, Ordering::Release);
        }
        #[cfg(feature = "period-probe")]
        if deferred {
            self.write_deferrals += 1;
        }
        let record = self.task_mut(slot);
        assert!(record.saved.is_none(), "task already runnable or parked");
        assert!(record.lent.is_none(), "a lent task made a call on the BSP");
        record.saved = Some(context);
        record.throttled = true;
        record.io_deferred = deferred;
    }

    #[cfg(feature = "serial-console")]
    pub(super) fn retry_shared_writes(&mut self, domains: &super::domains::State) {
        // Do not release the pending batch on request count alone. A
        // partially served branch may still have guaranteed sectors left.
        if deferred_writes() && !crate::cputime::early_io_window(domains.has_io_reservations()) {
            self.wake_throttled(true);
        }
    }

    /// Queue every throttled task again, at the start of a period. A task
    /// whose domain is still over its limit stays throttled.
    pub(super) fn unthrottle_all(&mut self) {
        self.wake_throttled(false);
    }

    fn wake_throttled(&mut self, deferred_only: bool) {
        reset_deferred_writes();
        // Each slot is visited once, so a task throttled again stays.
        for slot in 0..TASK_COUNT {
            self.unthrottle(slot, deferred_only);
        }
        #[cfg(feature = "serial-console")]
        for group in self.paged.groups() {
            for slot in self.paged.group(group) {
                self.unthrottle(slot, deferred_only);
            }
        }
    }

    fn unthrottle(&mut self, slot: usize, deferred_only: bool) {
        if !self
            .get(slot)
            .is_some_and(|task| task.throttled && (!deferred_only || task.io_deferred))
        {
            return;
        }
        #[cfg(feature = "period-probe")]
        if deferred_only {
            self.early_retries += 1;
        }
        let task = self.task_mut(slot);
        task.throttled = false;
        task.io_deferred = false;
        let context = task.saved.take().expect("a throttled task has a context");
        self.place(slot, context, None);
    }

    /// An AP may have published its return but still be waiting for the
    /// runtime lock. At rollover make such entitled tasks available for
    /// stealing without waiting for that AP's ticket. Never recall a
    /// running loan or offer a replacement on another AP's behalf.
    pub(super) fn settle_entitled_returns(&mut self) -> usize {
        let mut collected = 0;
        for cpu in 0..self.loans.len() {
            if let Some(slot) = self.loans[cpu]
                && self.task(usize::from(slot)).entitled()
            {
                self.collect_return(cpu, None);
                collected += usize::from(self.loans[cpu].is_none());
            }
        }
        collected
    }

    /// Move every queued task that is entitled again, at the start of a
    /// period, to the guaranteed band of the same CPU (ADR 0123).
    pub(super) fn promote_entitled(&mut self) {
        for slot in self.slots() {
            let Some(cpu) = READY.queue_of(slot) else {
                continue;
            };
            if !self.task(slot).entitled() {
                continue;
            }
            READY.remove(slot);
            GUARANTEED.push(cpu, slot);
            crate::cputime::note_promotion();
        }
    }

    #[cfg(feature = "serial-console")]
    /// Whether any task waits for the next period.
    pub(super) fn any_throttled(&self) -> bool {
        self.slots().any(|slot| self.task(slot).throttled)
    }

    /// Take for AP `cpu` a runnable task of a paged slot from the head of
    /// the BSP's queue, moving at most one fixed task, one that must
    /// restart on the BSP or one that AP `cpu` may not run from the head:
    /// to the tail or to its own CPUs (ADR 0125). An AP of an exclusive set
    /// takes nothing from it, since its tasks never wait there.
    fn pop_lendable(&mut self, cpu: usize) -> Option<(usize, x86::UserContext)> {
        if cpusets::dedicated().contains(cpu) {
            return None;
        }
        for _ in 0..2 {
            let (slot, context) = self.pop_queued(false, None)?;
            if !self.bound_to_bsp(slot) && cpusets::allows(cpu, self.cpu_domain(slot)) {
                return Some((slot, context));
            }
            self.set_runnable(slot, context);
        }
        None
    }

    /// Change the exclusive CPU sets with `change` and move every task that
    /// the change leaves where it may not run (ADR 0125). Tasks lent to
    /// `cpus`, whose owner changes, and tasks of `tenant` are called back
    /// first, so that no AP starts one after the change. Then every queued
    /// task that its queue's CPU no longer allows, and every lendable task
    /// on the BSP's queue, is placed again. The caller holds the kernel
    /// lock.
    #[cfg(feature = "serial-console")]
    pub(super) fn change_sets(&mut self, cpus: &CpuMask, tenant: u16, change: impl FnOnce()) {
        for cpu in 0..self.loans.len() {
            let Some(slot) = self.loans[cpu].map(usize::from) else {
                continue;
            };
            let domain = self.cpu_domain(slot);
            if (cpus.contains(cpu % MAX_CPUS) || crate::cputime::tenant_of(domain) == tenant)
                && let Some((slot, context)) = self.recall_from(cpu)
            {
                self.place(slot, context, Some(super::BOOTSTRAP_CPU_SLOT));
            }
        }
        // Local queues have one stable ID per task, independent of CPU.
        for slot in 0..crate::paging::object_layout().tasks() {
            let id = loans::RECORDS + slot;
            let Some(task) = self.get(slot).filter(|t| t.lent == Some(id as u16)) else {
                continue;
            };
            let owner = usize::from(task.home.expect("local queue owner"));
            if (cpus.contains(owner) || crate::cputime::tenant_of(self.cpu_domain(slot)) == tenant)
                && let Some((slot, context)) = self.recall_from(id)
            {
                self.place(slot, context, Some(super::BOOTSTRAP_CPU_SLOT));
            }
        }
        change();
        for band in bands() {
            for cpu in band.queued_cpus().iter() {
                for _ in 0..band.len(cpu) {
                    let Some(slot) = band.pop(cpu) else { break };
                    let movable = !self.bound_to_bsp(slot);
                    let stays = if cpu == super::BOOTSTRAP_CPU_SLOT {
                        !movable
                    } else {
                        cpusets::allows(cpu, self.cpu_domain(slot))
                    };
                    let target = if stays {
                        cpu
                    } else {
                        self.placement(slot, None)
                    };
                    band.push(target, slot);
                    if cpu == super::BOOTSTRAP_CPU_SLOT && target != cpu {
                        loans::note_placed();
                    }
                }
            }
        }
    }

    /// Called by BSP policy writers with RUNTIME held. Reclassify
    /// queued and running records before acknowledging the new policy.
    #[cfg(feature = "serial-console")]
    pub(super) fn reclassify(&mut self, affected: impl Fn(usize) -> bool) {
        for slot in 0..crate::paging::object_layout().tasks() {
            let Some(task) = self.get(slot) else { continue };
            let Some(id) = task.lent.map(usize::from) else {
                continue;
            };
            let domain = self.cpu_domain(slot);
            if domain == crate::cputime::NO_DOMAIN || !affected(usize::from(domain)) {
                continue;
            }
            let owner = task.home.map(usize::from);
            if id >= loans::RECORDS {
                loans::recall_for_policy();
            }
            if let Some((_, context)) = self.recall_from(id) {
                self.place(slot, context, owner);
            }
        }
    }

    fn forget_loan(&mut self, id: usize) -> usize {
        if id < loans::RECORDS {
            return usize::from(self.loans[id].take().expect("missing loan"));
        }
        let slot = id - loans::RECORDS;
        let task = self.task(slot);
        assert_eq!(task.lent, Some(id as u16));
        let owner = usize::from(task.home.expect("local task owner"));
        self.local[owner] = self.local[owner]
            .checked_sub(1)
            .expect("missing local task");
        slot
    }

    /// Take back the task lent to AP `cpu`, waiting for its slice to end.
    /// A task that waits on a mailbox becomes a parked record here, and
    /// there is no context to run.
    fn recall_from(&mut self, cpu: usize) -> Option<(usize, x86::UserContext)> {
        let expected = self.forget_loan(cpu);
        // SAFETY: The caller holds the kernel lock and lent the task.
        let returned = unsafe { loans::recall(cpu) };
        let slot = returned.slot;
        assert_eq!(slot, expected, "the AP returned another task");
        let task = self.task_mut(slot);
        task.lent = None;
        task.restart = returned.restart;
        task.restarts.returned(task.restart);
        assert!(task.waiting.is_none());
        if let Some(entry) = returned.waiting {
            assert!(!task.parked && task.saved.is_none());
            task.waiting = Some(entry);
            task.saved = Some(returned.context);
            task.parked = true;
            return None;
        }
        Some((slot, returned.context))
    }

    fn recall(&mut self, slot: usize) -> Option<x86::UserContext> {
        let cpu = self.get(slot)?.lent?;
        self.recall_from(usize::from(cpu))
            .map(|(_, context)| context)
    }

    #[cfg(feature = "serial-console")]
    /// Record that task `slot`, which a CPU runs, waits on mailbox entry
    /// `entry` (ADR 0114).
    pub(super) fn wait_on(&mut self, slot: usize, entry: usize) {
        let task = self.task_mut(slot);
        assert!(
            task.waiting.is_none() && !task.parked && task.saved.is_none(),
            "a running task already waits"
        );
        task.waiting = Some(entry);
    }

    #[cfg(feature = "serial-console")]
    /// Commit a registered wait after this CPU has stopped the task.
    pub(super) fn park(&mut self, slot: usize, context: x86::UserContext) {
        let task = self.task_mut(slot);
        assert!(
            task.waiting.is_some() && task.lent.is_none() && task.saved.is_none(),
            "parked a task that does not wait"
        );
        crate::paging::note_preemption(slot, false);
        task.restarts.returned(false);
        task.saved = Some(context);
        task.parked = true;
    }

    /// Only for finalized arrivals. Callers that still edit the root
    /// (space_mut), or are draining loans, must retain shared ownership.
    #[cfg(feature = "serial-console")]
    pub(super) fn admit(&mut self, slot: usize, context: x86::UserContext, message: bool) {
        use nova_abi::smp::Admission;
        let task = self.task(slot);
        assert!(task.saved.is_none() && task.lent.is_none() && task.waiting.is_none());
        assert!(queue_of(slot).is_none());
        let space = task.space.as_ref().expect("live arrival");
        if let Some(domain) = task.charge.domain {
            space.set_domain(domain as u16);
        }
        let domain = space.cpu_domain();
        let owner = self.placement(slot, None);
        let destination = nova_abi::smp::admission(
            owner,
            self.active_local(owner),
            READY.queued_cpus(),
            loans::idle_cpus(),
            Self::guaranteed_work(),
        );
        if destination == Admission::Shared
            || owner == super::BOOTSTRAP_CPU_SLOT
            || task.charge.domain != Some(usize::from(domain))
            || space.execution_cpu().is_some()
            || !space.resident_cpus().is_empty()
            || !cpusets::allows(owner, domain)
            || !loans::can_admit(domain, false)
            || !crate::cputime::can_renew(domain, true)
        {
            self.set_runnable(slot, context);
            return;
        }
        #[cfg(feature = "lock-profile")]
        loans::mark_arrival(slot, message, destination == Admission::Backlog);
        #[cfg(not(feature = "lock-profile"))]
        let _ = message;
        self.publish(owner, loans::RECORDS + slot, slot, context, 0);
    }

    #[cfg(feature = "serial-console")]
    /// Answer the wait of task `slot` on mailbox entry `entry` with `status`
    /// and `value`. Every observable waiter already owns its saved frame.
    pub(super) fn answer(&mut self, slot: usize, entry: usize, status: u64, value: u64) {
        // A sender without RUNTIME needs the endpoint, which the caller holds, so
        // a lent waiter is still parked and comes back at once.
        assert!(self.recall(slot).is_none(), "answered a running task");
        let task = self.task_mut(slot);
        assert_eq!(
            task.waiting.take(),
            Some(entry),
            "answered a task that does not wait"
        );
        assert!(task.parked && task.lent.is_none());
        task.parked = false;
        let mut context = task.saved.take().expect("a parked task has a context");
        context.set_status(status);
        context.set_value(value);
        if status == nova_abi::user::TASK_OK {
            self.admit(slot, context, true);
        } else {
            self.set_runnable(slot, context);
        }
    }

    #[cfg(feature = "serial-console")]
    /// End the wait of task `slot`, which retires and no CPU runs, and
    /// return the mailbox entry it waited on.
    pub(super) fn cancel_wait(&mut self, slot: usize) -> Option<usize> {
        let task = self.task_mut(slot);
        assert!(task.lent.is_none(), "cancelled the wait of a lent task");
        if task.parked {
            task.parked = false;
            task.saved = None;
        }
        task.waiting.take()
    }

    #[cfg(feature = "serial-console")]
    /// The parked task with the lowest slot and the mailbox entry it waits
    /// on.
    pub(super) fn first_parked(&self) -> Option<(usize, usize)> {
        self.slots().find_map(|slot| {
            let task = self.task(slot);
            if task.lent == Some((loans::RECORDS + slot) as u16) {
                return loans::parked_entry(slot).map(|entry| (slot, entry));
            }
            task.parked
                .then(|| (slot, task.waiting.expect("a parked task waits")))
        })
    }

    /// Queue the task that AP `cpu` returned after its slice, unless the
    /// runtime already took it back. It stays on that AP's queue.
    /// With `again`, offer AP `cpu` the next lendable task at once, so that
    /// it need not wait for the BSP's next tick or yield (ADR 0113): its own
    /// queue's head first (ADR 0118).
    pub(super) fn settle_loan(
        &mut self,
        cpu: usize,
        again: bool,
        supervisor: Option<super::Program>,
    ) {
        // The lock profile uses SELECT for AP collection and refill only.
        #[cfg(feature = "lock-profile")]
        let _dispatch = super::metrics::Timer::new(super::metrics::SELECT);
        if let Some(id) = loans::stopped(cpu) {
            // A competing recall can retire and reuse the slot before
            // this AP enters the runtime. Never collect another AP's return.
            if self
                .get(id - loans::RECORDS)
                .is_some_and(|task| task.lent == Some(id as u16) && task.home == Some(cpu as u16))
            {
                self.collect_return(id, supervisor);
            }
        }
        let mut yielded = self.collect_return(cpu, supervisor).unwrap_or(false);
        for id in loans::records(cpu).skip(1) {
            if let Some(done) = self.collect_return(id, supervisor) {
                yielded = done;
            } else if self.loans[id].is_some() {
                let (slot, context) = self.recall_from(id).expect("a bank task runs");
                self.place(slot, context, Some(cpu));
            }
        }
        // Give admitted local work a turn after a yielding primary.
        // A local return with competing arrivals goes to shared selection.
        if yielded && loans::has_local(cpu) && !Self::guaranteed_work() {
            return;
        }
        if !again || self.loans[cpu].is_some() || !self.lendable() || !self.lend_to(cpu) || !yielded
        {
            return;
        }
        // A local admission needs no primary and no staged bank.
        let Some(current) = self.loans[cpu].map(usize::from) else {
            return;
        };
        let domain = self.cpu_domain(current);
        if self.task(current).entitled() || !crate::cputime::can_renew(domain, true) {
            return;
        }
        for id in loans::records(cpu).skip(1) {
            if !self.stage_next(cpu, id) {
                break;
            }
        }
    }

    fn stage_next(&mut self, cpu: usize, id: usize) -> bool {
        let len = READY.len(cpu);
        if len == 0 || (len == 1 && !loans::idle_cpus().is_empty()) || Self::guaranteed_work() {
            return false;
        }
        // Preserve local weight order and leave work visible to thieves.
        #[cfg(feature = "benchmark")]
        let selecting = super::domain_metrics::stamp();
        let Some((slot, stolen)) = self.select_ordinary(cpu, true) else {
            return false;
        };
        let domain = self.cpu_domain(slot);
        #[cfg(feature = "benchmark")]
        super::domain_metrics::dequeue(domain, self.task(slot).queued_at, selecting);
        if stolen {
            loans::note_stolen();
        } else {
            loans::note_own(cpu);
        }
        let context = self.task_mut(slot).saved.take().expect("queued task");
        // The runtime owner excludes changes to all ancestor limits.
        assert_eq!(crate::cputime::reserve_slice(domain), Some(0));
        self.publish(cpu, id, slot, context, 0);
        true
    }

    fn collect_return(&mut self, cpu: usize, _supervisor: Option<super::Program>) -> Option<bool> {
        // SAFETY: The caller holds the kernel lock.
        if let Some(returned) = unsafe { loans::take_returned(cpu) } {
            let slot = returned.slot;
            let expected = self.forget_loan(cpu);
            assert_eq!(slot, expected, "the AP returned another task");
            let task = self.task_mut(slot);
            task.lent = None;
            task.restart = returned.restart;
            let owner = usize::from(task.home.expect("returned task owner"));
            task.restarts.returned(task.restart);
            assert!(task.waiting.is_none());
            let context = returned.context;
            {
                // Do not expose a transient queue entry to the polling BSP.
                // The loan is consumed. Exactly one destination gets the frame.
                #[cfg(feature = "serial-console")]
                if returned.restart
                    && let Some(program) = _supervisor
                    && super::rotation::offer_restart(self, program, slot, &context)
                {
                    return Some(false);
                }
                let domain = self.cpu_domain(slot);
                if cpu < loans::RECORDS
                    && (returned.yielded || (returned.timer && !Self::placed_work()))
                    && !self.bound_to_bsp(slot)
                    && loans::can_admit(domain, returned.yielded)
                    && cpusets::allows(owner, domain)
                    && crate::cputime::can_renew(domain, true)
                {
                    self.publish(owner, loans::RECORDS + slot, slot, context, 0);
                } else {
                    self.place(slot, context, Some(owner));
                }
            }
            return Some(returned.yielded);
        }
        None
    }

    /// End a loan after this AP has left the root on exit or park.
    #[cfg(feature = "serial-console")]
    pub(super) fn consume_loan(&mut self, slot: usize, cpu: usize) {
        assert!(
            self.is_lent_to(slot, cpu),
            "an AP consumed a task it does not hold"
        );
        let cpu = usize::from(self.task(slot).lent.expect("missing loan"));
        assert_eq!(self.forget_loan(cpu), slot);
        self.task_mut(slot).lent = None;
        // SAFETY: The caller holds the kernel lock on AP `cpu`, which left
        // the task's root and released its execution.
        unsafe { loans::consume(cpu) };
    }

    /// Whether slot `slot` is lent to AP `cpu`.
    #[cfg(feature = "serial-console")]
    pub(super) fn is_lent_to(&self, slot: usize, cpu: usize) -> bool {
        self.get(slot).and_then(|task| task.lent).is_some_and(|id| {
            let id = usize::from(id);
            if id >= loans::RECORDS {
                id == loans::RECORDS + slot && self.task(slot).home == Some(cpu as u16)
            } else {
                id % MAX_CPUS == cpu && self.loans[id] == Some(slot as u16)
            }
        })
    }

    /// Whether any lent task can run. If none can, none parks or is answered
    /// while the caller holds the kernel lock, so false is final. A task can
    /// be answered on a CPU already visited by one that parks on the next.
    /// Such a scan counts as true.
    #[cfg(feature = "serial-console")]
    pub(super) fn any_lent(&self) -> bool {
        let changes = loans::park_changes();
        loans::banks().any(|cpu| self.lent_to(cpu)) || loans::park_changes() != changes
    }

    /// Check that a slot is runnable exactly when it is queued, only live
    /// slots are, the BSP's queue holds every runnable slot, and each lent
    /// task is live, not runnable and recorded as its AP's loan. Return the
    /// live and runnable slots. Any CPU may check under the kernel lock.
    pub(super) fn check_queue(&self) -> Result<(usize, usize), &'static str> {
        let (mut live, mut runnable) = (0, 0);
        let mut local = [0u16; MAX_CPUS];
        for slot in self.slots() {
            let task = self.task(slot);
            if let Some(cpu) = task.lent
                && (task.saved.is_some()
                    || task.space.is_none()
                    || if usize::from(cpu) >= loans::RECORDS {
                        usize::from(cpu) != loans::RECORDS + slot || task.home.is_none()
                    } else {
                        self.loans[usize::from(cpu)] != Some(slot as u16)
                    })
            {
                return Err("a lent task is runnable, retired or unrecorded");
            }
            if task
                .lent
                .is_some_and(|id| usize::from(id) >= loans::RECORDS)
            {
                local[usize::from(task.home.expect("local owner"))] += 1;
            }
            if task.is_runnable() != queue_of(slot).is_some() {
                return Err("a slot is runnable but not queued, or the reverse");
            }
            if READY.queue_of(slot).is_some() && GUARANTEED.queue_of(slot).is_some() {
                return Err("a slot is queued in both bands");
            }
            if queue_of(slot).is_some_and(|cpu| cpu != super::BOOTSTRAP_CPU_SLOT)
                && self.bound_to_bsp(slot)
            {
                return Err("a task bound to the BSP is queued on an AP");
            }
            if task.saved.is_some() && task.space.is_none() {
                return Err("a retired slot is runnable or parked");
            }
            if task.parked && (task.waiting.is_none() || task.saved.is_none()) {
                return Err("a parked task does not wait or has no context");
            }
            if task.throttled
                && (task.saved.is_none()
                    || task.parked
                    || task.waiting.is_some()
                    || task.lent.is_some())
            {
                return Err("a throttled task has no context, waits or is lent");
            }
            if task.waiting.is_some() && (!task.parked || task.lent.is_some()) {
                return Err("a registered waiter still has an execution loan");
            }
            live += usize::from(task.space.is_some());
            runnable += usize::from(task.is_runnable());
        }
        if (0..MAX_CPUS)
            .map(|cpu| READY.len(cpu) + GUARANTEED.len(cpu))
            .sum::<usize>()
            != runnable
        {
            return Err("the run queues' lengths differ from the runnable slots");
        }
        if local != self.local {
            return Err("local task ownership count mismatch");
        }
        Ok((live, runnable))
    }

    pub(super) fn guaranteed_work() -> bool {
        GUARANTEED.has_work()
    }

    /// Whether no slot is queued, as at program start and after the last
    /// task retires.
    pub(super) fn queue_is_empty() -> bool {
        #[cfg(feature = "serial-console")]
        if super::mailboxes::reply_ready() {
            return false;
        }
        !READY.has_work() && !GUARANTEED.has_work()
    }

    /// The lowest paged slot without a record.
    #[cfg(feature = "serial-console")]
    pub(super) fn free_paged(&self) -> Option<usize> {
        self.paged.first_empty(TASK_COUNT)
    }

    /// Allocate and map the object page of paged slot `slot` and give it an
    /// empty record. Return the frame that backs it and how many recycled
    /// frames it reused.
    #[cfg(feature = "serial-console")]
    pub(super) fn create(
        &mut self,
        programs: &mut super::Programs,
        slot: usize,
    ) -> Result<usize, u64> {
        assert!(slot >= TASK_COUNT && !self.paged.contains(slot));
        let (frame, reused) = super::objects::map(programs, object_page(slot))?;
        // SAFETY: The page was just mapped for this empty slot, and keeps its
        // frame until `destroy` takes it back. Task has no drop glue that
        // could run on the zeroed contents being overwritten.
        unsafe {
            page(slot).write(Page {
                frame,
                task: Task::new(),
            });
        }
        // SAFETY: The runtime just mapped this record. Page excludes the
        // index tail and removal precedes unmap under the same lock.
        let inserted = unsafe { self.paged.fill(slot) };
        assert!(inserted);
        Ok(reused)
    }

    /// Remove paged slot `slot`'s empty record and return its page's frame
    /// scrubbed.
    #[cfg(feature = "serial-console")]
    pub(super) fn destroy(&mut self, programs: &mut super::Programs, slot: usize) {
        assert!(
            self.task(slot).is_empty(),
            "a task record still holds state"
        );
        assert!(self.paged.empty(slot));
        // SAFETY: The emptied slot's mapped page holds the frame `create`
        // stored, and its empty record owns nothing else. Nothing refers into
        // the page any longer.
        unsafe {
            let frame = ptr::addr_of!((*page(slot)).frame).read();
            super::objects::unmap(programs, object_page(slot), frame);
        }
    }

    /// Whether slot `slot` is a paged slot with a record.
    #[cfg(feature = "serial-console")]
    pub(super) fn is_paged(&self, slot: usize) -> bool {
        slot >= TASK_COUNT && self.paged.contains(slot)
    }
}
