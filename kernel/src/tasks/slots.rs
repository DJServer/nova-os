//! Task records: everything the runtime keeps for one task slot (ADR 0103).
//!
//! A record holds the task's address space, its saved context while it is
//! not running, its state as a child of the program's first task and what
//! its domain is charged for it. Slots below `TASK_COUNT` are the fixed
//! slots of every program, and their records live in the runtime. Higher
//! slots, which only the domain supervisor's children use, keep their
//! records in kernel object pages charged to the child's domain as one
//! frame. A paged record exists from the child's admission until its parent
//! collects it. The BSP owns every record with the rest of the runtime and
//! changes them only in task gates with interrupts masked.
//!
//! A record's saved context and its place in a run queue change together:
//! a task is runnable exactly when its slot is queued on a CPU's run queue
//! (ADR 0109). Ordinary tasks are queued on the BSP's queue, which the
//! scheduler takes in FIFO order in constant time.

use nova_abi::{objects::MAX_TASKS as MAX_SLOTS, smp::CpuQueues};
use nova_hal::x86;

use super::TASK_COUNT;
use crate::paging::TaskAddressSpace;

#[cfg(feature = "serial-console")]
use core::ptr;
#[cfg(feature = "serial-console")]
use nova_abi::{
    PhysicalFrame,
    objects::{self, Filled, MAX_TASKS},
};

/// One task slot's record.
pub(super) struct Task {
    /// The address space while the task is live.
    pub(super) space: Option<TaskAddressSpace>,
    /// The saved context of a task that waits to be scheduled. Its slot is
    /// queued exactly while this holds a context.
    runnable: Option<x86::UserContext>,
    /// The task's state as a child of the program's first task.
    #[cfg(feature = "serial-console")]
    pub(super) child: super::children::State,
    /// What the task's domain is charged for it.
    #[cfg(feature = "serial-console")]
    pub(super) charge: super::domains::Charge,
}

impl Task {
    pub(super) const fn new() -> Self {
        Self {
            space: None,
            runnable: None,
            #[cfg(feature = "serial-console")]
            child: super::children::State::Empty,
            #[cfg(feature = "serial-console")]
            charge: super::domains::Charge::new(),
        }
    }

    /// Whether nothing remains in the record.
    #[cfg(feature = "serial-console")]
    fn is_empty(&self) -> bool {
        self.space.is_none()
            && self.runnable.is_none()
            && matches!(self.child, super::children::State::Empty)
            && self.charge.is_empty()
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
const _: () = assert!(size_of::<Page>() <= 4096);
#[cfg(feature = "serial-console")]
const _: () = assert!(TASK_COUNT < MAX_TASKS && MAX_TASKS.is_multiple_of(64));

#[cfg(feature = "serial-console")]
fn object_page(slot: usize) -> usize {
    objects::task_page(slot).expect("a task slot has an object page")
}

#[cfg(feature = "serial-console")]
fn page(slot: usize) -> *mut Page {
    ptr::with_exposed_provenance_mut(paging_address(slot) as usize)
}

#[cfg(feature = "serial-console")]
fn paging_address(slot: usize) -> u64 {
    crate::paging::object_address(object_page(slot))
}

/// Run queues of the program's task slots. The BSP runtime owns the slots
/// and queues ordinary tasks only on its own CPU.
static READY: CpuQueues<MAX_SLOTS> = CpuQueues::new();

const _: () = assert!(super::TASK_COUNT <= MAX_SLOTS);

/// The records of the running program.
pub(super) struct Tasks {
    fixed: [Task; TASK_COUNT],
    /// The paged slots that hold a record.
    #[cfg(feature = "serial-console")]
    paged: Filled<{ MAX_TASKS / 64 }>,
}

impl Tasks {
    pub(super) const fn new() -> Self {
        Self {
            fixed: [const { Task::new() }; TASK_COUNT],
            #[cfg(feature = "serial-console")]
            paged: Filled::new(),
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

    /// The address space of slot `slot`, if the slot has a live task.
    pub(super) fn space(&self, slot: usize) -> Option<&TaskAddressSpace> {
        self.get(slot)?.space.as_ref()
    }

    pub(super) fn space_mut(&mut self, slot: usize) -> Option<&mut TaskAddressSpace> {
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
        self.task(slot).runnable.is_some()
    }

    /// Save `context` for slot `slot` and queue the slot at the tail of the
    /// BSP's run queue. The slot must not be runnable already.
    pub(super) fn set_runnable(&mut self, slot: usize, context: x86::UserContext) {
        let record = self.task_mut(slot);
        assert!(record.runnable.is_none(), "task already runnable");
        record.runnable = Some(context);
        READY.push(super::BOOTSTRAP_CPU_SLOT, slot);
    }

    /// Take slot `slot`'s saved context and remove it from its run queue.
    pub(super) fn take_runnable(&mut self, slot: usize) -> Option<x86::UserContext> {
        let context = self.get_mut(slot)?.runnable.take();
        assert_eq!(
            READY.remove(slot).is_some(),
            context.is_some(),
            "a runnable task must be queued"
        );
        context
    }

    /// Take the head of the BSP's run queue and its saved context.
    pub(super) fn pop_runnable(&mut self) -> Option<(usize, x86::UserContext)> {
        let slot = READY.pop(super::BOOTSTRAP_CPU_SLOT)?;
        let context = self
            .task_mut(slot)
            .runnable
            .take()
            .expect("a queued task must be runnable");
        Some((slot, context))
    }

    /// Check that a slot is runnable exactly when it is queued, only live
    /// slots are, and the BSP's queue holds every runnable slot. Return the
    /// live and runnable slots. Any CPU may check under the kernel lock.
    pub(super) fn check_queue(&self) -> Result<(usize, usize), &'static str> {
        let (mut live, mut runnable) = (0, 0);
        for slot in self.slots() {
            let task = self.task(slot);
            if task.runnable.is_some() != READY.queue_of(slot).is_some() {
                return Err("a slot is runnable but not queued, or the reverse");
            }
            if task.runnable.is_some() && task.space.is_none() {
                return Err("a retired slot is runnable");
            }
            live += usize::from(task.space.is_some());
            runnable += usize::from(task.runnable.is_some());
        }
        if READY.len(super::BOOTSTRAP_CPU_SLOT) != runnable {
            return Err("the run queue length differs from the runnable slots");
        }
        Ok((live, runnable))
    }

    /// Whether no slot is queued, as at program start and after the last
    /// task retires.
    pub(super) fn queue_is_empty() -> bool {
        !READY.has_work()
    }

    /// The lowest paged slot without a record.
    #[cfg(feature = "serial-console")]
    pub(super) fn free_paged(&self) -> Option<usize> {
        self.paged.iter_empty().find(|&slot| slot >= TASK_COUNT)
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
        assert!(self.paged.fill(slot));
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
