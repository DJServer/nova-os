use core::{fmt::Write, mem};
use nova_abi::smp::{CpuMask, KernelLock, MAX_CPUS};
use nova_abi::{
    FrameAllocator,
    ipc::{CLOSED, DENIED, OK, Reply},
    user::{
        CONSOLE_INVALID_BYTE, CONSOLE_IO_ERROR, DISPATCH, HELLO_EXIT_MARKER, RESTART, STACK_TOP,
        START_ASYNC,
    },
};
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, ipc, kernel_stack_bottom,
    paging::{
        FRAME_WORDS, FrameWindow, MAX_TASK_FRAMES, TaskAddressSpace, TaskTemplate, WindowFrame,
    },
};

mod authority;
#[cfg(feature = "serial-console")]
mod buffers;
#[cfg(feature = "serial-console")]
mod children;
#[cfg(feature = "serial-console")]
mod diskio;
#[cfg(feature = "serial-console")]
mod display;
#[cfg(feature = "serial-console")]
mod domains;
#[cfg(feature = "serial-console")]
mod mailboxes;
#[cfg(feature = "serial-console")]
mod objects;
mod slots;
#[cfg(feature = "serial-console")]
mod vfs;

pub const SERVICE_COUNT: usize = 2;
pub const TASK_COUNT: usize = 2 * SERVICE_COUNT;
const EXIT_MARKERS: [u64; TASK_COUNT] = [0x4e4f5641, 0x4e4f5642, 0x4e4f5643, 0x4e4f5644];
pub(crate) const BOOTSTRAP_CPU_SLOT: usize = 0;

/// The CPU slot of the CPU running this kernel path. Only the BSP runs
/// ordinary tasks and their system calls so far, so every path that reaches
/// the runtime runs on slot 0. The per-CPU state below is indexed by this
/// slot, so that APs can take the same paths once they run ordinary tasks.
fn this_cpu() -> usize {
    BOOTSTRAP_CPU_SLOT
}

// The recycled-frame pool needs no room reserved for these tasks: its
// storage holds every usable frame and is attached at boot, before the
// first task starts (ADR 0102, ADR 0107).

pub const fn service_group(task: usize) -> usize {
    task / 2
}

pub const fn peer(task: usize) -> usize {
    task ^ 1
}

fn is_client(task: usize) -> bool {
    task.is_multiple_of(2)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Demo,
    Hello,
    #[cfg(feature = "serial-console")]
    Increment(u64),
    #[cfg(feature = "serial-console")]
    Launcher,
    #[cfg(feature = "serial-console")]
    Init,
    #[cfg(feature = "serial-console")]
    Buffers,
    #[cfg(feature = "serial-console")]
    Shell,
    /// The desktop server from the RAM filesystem, with up to two clients.
    #[cfg(feature = "serial-console")]
    Desktop,
    /// The resource-domain supervisor from the RAM filesystem (ADR 0094).
    #[cfg(feature = "serial-console")]
    Domains,
    /// The same supervisor in its scale scenario, with the argument
    /// `tenants` and a tree that holds every frame (ADR 0105).
    #[cfg(feature = "serial-console")]
    Tenants,
    /// The same supervisor in its CPU isolation scenario, with the argument
    /// `cpu` (ADR 0123).
    #[cfg(feature = "serial-console")]
    Cpu,
    /// The same supervisor in its namespace scenario, with the argument
    /// `namespaces` (ADR 0128).
    #[cfg(feature = "serial-console")]
    Namespaces,
    /// The same supervisor in its disk quota scenario, with the argument
    /// `disk` (ADR 0129).
    #[cfg(feature = "serial-console")]
    Disk,
    /// The same supervisor in its disk I/O scenario, with the argument `io`
    /// (ADR 0130).
    #[cfg(feature = "serial-console")]
    Io,
    /// The resource manager from the RAM filesystem, which keeps tenants
    /// from a configuration on the data volume (ADR 0131).
    #[cfg(feature = "serial-console")]
    Manager,
}

impl Program {
    fn uses_services(self) -> bool {
        match self {
            Self::Demo => true,
            Self::Hello => false,
            #[cfg(feature = "serial-console")]
            Self::Increment(_) => true,
            #[cfg(feature = "serial-console")]
            Self::Launcher
            | Self::Init
            | Self::Buffers
            | Self::Shell
            | Self::Desktop
            | Self::Domains
            | Self::Tenants
            | Self::Cpu
            | Self::Namespaces
            | Self::Disk
            | Self::Io
            | Self::Manager => false,
        }
    }

    #[cfg(feature = "serial-console")]
    fn frame_label(self) -> &'static str {
        match self {
            Self::Demo => "Demo",
            Self::Hello => "Program",
            Self::Increment(_) => "Increment",
            Self::Launcher => "Launcher",
            Self::Init => "Init",
            Self::Buffers => "Buffers",
            Self::Shell => "Shell",
            Self::Desktop => "Desktop",
            Self::Domains => "Domains",
            Self::Tenants => "Tenants",
            Self::Cpu => "CPU",
            Self::Namespaces => "Namespaces",
            Self::Disk => "Disk",
            Self::Io => "Io",
            Self::Manager => "Manager",
        }
    }

    /// Programs run by the resource-domain supervisor.
    #[cfg(feature = "serial-console")]
    pub(crate) fn supervises_domains(self) -> bool {
        matches!(
            self,
            Self::Domains
                | Self::Tenants
                | Self::Cpu
                | Self::Namespaces
                | Self::Disk
                | Self::Io
                | Self::Manager
        )
    }

    /// Programs whose parent may share buffers with its children.
    #[cfg(feature = "serial-console")]
    fn shares_buffers(self) -> bool {
        matches!(self, Self::Buffers | Self::Desktop) || self.supervises_domains()
    }

    #[cfg(feature = "serial-console")]
    fn manages_children(self) -> bool {
        matches!(
            self,
            Self::Launcher | Self::Init | Self::Buffers | Self::Shell | Self::Desktop
        ) || self.supervises_domains()
    }
}

pub struct Programs {
    pub kernel_root: u64,
    allocator: FrameAllocator<'static>,
    window: FrameWindow,
    template: TaskTemplate<'static>,
    hello: Option<TaskTemplate<'static>>,
    #[cfg(feature = "serial-console")]
    ramfs: Option<&'static crate::ram_programs::RamPrograms>,
    #[cfg(feature = "serial-console")]
    display: Option<crate::paging::DisplayMapping>,
}

impl Programs {
    pub fn new(
        kernel_root: u64,
        allocator: FrameAllocator<'static>,
        window: FrameWindow,
        template: TaskTemplate<'static>,
        hello: Option<TaskTemplate<'static>>,
        #[cfg(feature = "serial-console")] ramfs: Option<&'static crate::ram_programs::RamPrograms>,
        #[cfg(feature = "serial-console")] display: Option<crate::paging::DisplayMapping>,
    ) -> Self {
        Self {
            kernel_root,
            allocator,
            window,
            template,
            hello,
            #[cfg(feature = "serial-console")]
            ramfs,
            #[cfg(feature = "serial-console")]
            display,
        }
    }

    #[cfg(feature = "serial-console")]
    pub fn memory(&self) -> &nova_abi::Summary {
        self.allocator.summary()
    }

    #[cfg(feature = "serial-console")]
    pub fn has_hello(&self) -> bool {
        self.hello.is_some()
    }

    #[cfg(feature = "serial-console")]
    pub fn has_shell(&self) -> bool {
        self.ramfs
            .and_then(crate::ram_programs::RamPrograms::shell)
            .is_some()
    }

    #[cfg(feature = "serial-console")]
    pub fn has_desktop(&self) -> bool {
        self.ramfs
            .is_some_and(|catalog| catalog.desktop().is_some() && catalog.session().is_some())
    }

    #[cfg(feature = "serial-console")]
    pub fn has_domains(&self) -> bool {
        self.ramfs
            .and_then(crate::ram_programs::RamPrograms::domains)
            .is_some()
    }

    #[cfg(feature = "serial-console")]
    pub fn has_manager(&self) -> bool {
        self.ramfs
            .and_then(crate::ram_programs::RamPrograms::manager)
            .is_some()
    }
}

struct Runtime {
    programs: Programs,
    program: Program,
    #[cfg(feature = "serial-console")]
    expected_returned_frames: usize,
    #[cfg(feature = "serial-console")]
    children: children::Children,
    #[cfg(feature = "serial-console")]
    buffers: buffers::Buffers,
    #[cfg(feature = "serial-console")]
    mailboxes: mailboxes::Mailboxes,
    /// The task that holds the display grant.
    #[cfg(feature = "serial-console")]
    display_owner: Option<usize>,
    #[cfg(feature = "serial-console")]
    storage: crate::storage::Storage,
    #[cfg(feature = "serial-console")]
    vfs: nova_abi::vfs::Handles,
    #[cfg(feature = "serial-console")]
    domains: domains::State,
    tasks: slots::Tasks,
    /// The task slot each CPU slot runs, whose execution that CPU owns.
    current: [Option<u16>; MAX_CPUS],
    waiting_ipc: [Option<IpcWait>; TASK_COUNT],
    services: [ServiceState; SERVICE_COUNT],
    retired_services: [Option<[Option<u64>; MAX_TASK_FRAMES]>; SERVICE_COUNT],
    clients_clean: bool,
}

#[cfg(feature = "benchmark")]
use nova_hal::metrics;

/// The ordinary task runtime, from program startup until the last task
/// retires. Every CPU that reads or changes it holds the kernel lock, with
/// interrupts masked, for one short access at a time. See ADR 0111.
static RUNTIME: KernelLock<RuntimeSlot> = KernelLock::new(RuntimeSlot(None));

/// The runtime slot behind the kernel lock.
struct RuntimeSlot(Option<Runtime>);

// SAFETY: The lock serializes every access. The frame window maps its
// scratch page with a local invalidation after each change, which suffices
// for any CPU that maps it under the lock under the bootstrap root: no CPU
// touches the window outside its own mapping (ADR 0117). The device rings
// belong to the BSP's drivers, and only the BSP serves the calls that use
// them. APs serve lent tasks' mailbox, yield and heap calls, and an observer
// AP reads task records and their atomics (`check_runtime`).
unsafe impl Send for RuntimeSlot {}

#[expect(
    clippy::large_enum_variant,
    reason = "Each service keeps its blocking continuation inline in a fixed slot"
)]
enum ServiceState {
    Ready,
    BlockingClient(x86::UserContext),
    RunningAsync,
    Finished,
}

struct IpcWait {
    mailbox: usize,
    context: x86::UserContext,
}

impl Runtime {
    fn index_for_root(&self, root: u64) -> usize {
        self.tasks
            .live()
            .find(|&slot| self.task(slot).root() == root)
            .expect("unknown task root")
    }

    fn task(&self, index: usize) -> &TaskAddressSpace {
        self.tasks.space(index).expect("missing live task")
    }

    /// What task `index` may ask of the kernel; nothing for a slot
    /// without a live task (docs/adr/kernel-task-authority.md).
    fn authority(&self, index: usize) -> authority::Authority {
        self.tasks
            .get(index)
            .filter(|record| record.space.is_some())
            .map_or(authority::Authority::NONE, |record| record.authority)
    }

    /// The task CPU `cpu` runs.
    fn current(&self, cpu: usize) -> Option<usize> {
        self.current[cpu].map(usize::from)
    }

    fn release_current(&mut self, cpu: usize) {
        if let Some(index) = self.current[cpu].take().map(usize::from) {
            let task = self.task(index);
            assert!(!task.resident_cpus().contains(cpu));
            assert!(task.release_execution(cpu));
        }
    }

    fn take_runnable(&mut self, index: usize) -> Option<(u64, x86::UserContext)> {
        let context = self.tasks.take_runnable(index)?;
        Some((self.task(index).root(), context))
    }

    /// Start the next CPU period if the current one ended, queue the tasks
    /// that waited for it (ADR 0122) and move queued tasks that are entitled
    /// again to the guaranteed band (ADR 0123).
    fn roll_cpu_period(&mut self) {
        if crate::cputime::roll_period() {
            // Disk I/O shares the CPU's period (ADR 0130).
            #[cfg(feature = "serial-console")]
            self.domains.roll_io();
            self.tasks.unthrottle_all();
            self.tasks.promote_entitled();
        }
    }

    /// Take the task at the head of the BSP's run queue, the guaranteed
    /// band first. The current task, if it stays runnable, is queued at the
    /// tail afterwards.
    fn take_next(&mut self) -> Option<(usize, u64, x86::UserContext)> {
        self.take_next_for(None)
    }

    /// As [`Self::take_next`], for a tick that would stop task `current`:
    /// only another entitled task replaces an entitled one (ADR 0123), and
    /// only an ordinary task that `current` does not run before by weight
    /// replaces an ordinary one (ADR 0124).
    fn take_next_for(&mut self, current: Option<usize>) -> Option<(usize, u64, x86::UserContext)> {
        #[cfg(feature = "benchmark")]
        let _select = metrics::Timer::new(metrics::SELECT);
        let entitled_only = current.is_some_and(|current| self.tasks.is_entitled(current));
        let (index, context) = self.tasks.pop_runnable(entitled_only, current)?;
        Some((index, self.task(index).root(), context))
    }

    /// Take a task for the BSP, whose current task cannot go on: the head of
    /// its run queue. Otherwise idle APs are offered the tasks placed on
    /// them, the BSP runs a task still queued on an AP, and while tasks are
    /// lent and none is queued, the BSP idles until an AP returns one or a
    /// lent task answers a waiter (ADR 0115, ADR 0118, ADR 0120). When every live
    /// task waits, no send can answer them, so the parked waiter with the
    /// lowest slot is answered with empty and runs (ADR 0114).
    fn take_or_idle(&mut self) -> Next {
        self.roll_cpu_period();
        if let Some(next) = self.take_next() {
            return Next::Run(next);
        }
        #[cfg(feature = "serial-console")]
        {
            // Idle APs take their own queues first; the BSP then runs what
            // is left rather than idle beside queued work (ADR 0120).
            let offered = self.tasks.lend();
            if let Some((index, context)) = self.tasks.steal_for_bsp() {
                return Next::Steal((index, self.task(index).root(), context), offered);
            }
            // Throttled tasks run again next period, which a PIT tick of
            // the idle BSP starts (ADR 0122). Until then no wait is broken.
            if self.tasks.any_lent() || self.tasks.any_throttled() {
                return Next::Idle(offered);
            }
            // The answered waiter is the only queued task.
            if mailboxes::break_wait(self) {
                return Next::Run(self.take_next().expect("an answered waiter is queued"));
            }
        }
        Next::Done
    }
}

impl Runtime {
    /// Queue the BSP's current task `current`, which a tick or yield stops
    /// with `context`, on an AP when it is an ordinary task that an AP may
    /// take, and offer idle APs their tasks. Return the APs to wake, or
    /// `None` if the task stays on the BSP (ADR 0118).
    #[cfg(feature = "serial-console")]
    fn hand_off(&mut self, current: usize, context: x86::UserContext) -> Option<CpuMask> {
        if !self.tasks.placed_on_ap(current) {
            return None;
        }
        self.tasks.set_runnable(current, context);
        crate::ap::loans::note_handed();
        Some(self.tasks.lend())
    }
}

/// Hand the BSP's current ordinary task to an AP at a tick or yield that
/// found nothing else for the BSP, and switch to the BSP's next task, idling
/// first if none is left (ADR 0118). Return false if the task stays.
#[cfg(feature = "serial-console")]
fn hand_off_current(context: &mut x86::UserContext, current: usize) -> bool {
    let Some(offered) = with_runtime_mut(|runtime| runtime.hand_off(current, *context)) else {
        return false;
    };
    crate::ap::loans::wake(offered);
    let (_, root, next) = next_for_bsp().expect("the handed task is live");
    switch_user_frame(context, root, next);
    true
}

/// Whether AP run queues hold tasks that an AP may take. An AP checks this
/// before it idles, without the kernel lock (ADR 0118).
pub(crate) fn placed_work() -> bool {
    slots::Tasks::placed_work()
}

/// What the BSP does when its current task cannot go on. Two variants
/// carry a context, which moves once per switch, as an Option of it did
/// before.
enum Next {
    /// Run this task: its slot, root and context.
    Run((usize, u64, x86::UserContext)),
    /// Wake these APs, offered tasks, and run this task, which was queued on
    /// an AP (ADR 0120).
    #[cfg_attr(not(feature = "serial-console"), expect(dead_code))]
    Steal((usize, u64, x86::UserContext), CpuMask),
    /// Wake these APs, offered tasks, and wait for a lent task to come
    /// back or to answer a waiter.
    #[cfg_attr(not(feature = "serial-console"), expect(dead_code))]
    Idle(CpuMask),
    /// No other task is live.
    Done,
}

/// Take the BSP's next task when its current one cannot go on: it waits on
/// a mailbox or for a child, or it retired. While only lent tasks can make
/// progress, the BSP leaves the current task's root and execution, so that
/// an AP may run it once it is answered, and halts instead of calling a
/// lent task back (ADR 0115). An AP that returns a task or serves a call
/// wakes it, and so does each PIT tick (ADR 0116). Return `None` when no
/// other task is live.
fn next_for_bsp() -> Option<(usize, u64, x86::UserContext)> {
    let mut idled = false;
    loop {
        match with_runtime_mut(Runtime::take_or_idle) {
            Next::Run(next) => return Some(next),
            Next::Steal(next, offered) => {
                crate::ap::loans::wake(offered);
                return Some(next);
            }
            Next::Done => return None,
            Next::Idle(offered) => {
                crate::ap::loans::wake(offered);
                if !idled {
                    idled = true;
                    leave_current();
                    crate::ap::loans::note_idle();
                }
                // Mark the BSP idle before the last look at its queue, so
                // that an AP that queues a task afterwards wakes it. Every
                // wake leads to a check under the lock, which also notices
                // that the last lent task parked instead of queuing. Tasks
                // placed on APs wait for those APs.
                crate::ap::loans::set_bsp_idle(true);
                if slots::Tasks::bsp_queue_is_empty() {
                    // SAFETY: The BSP is in ring zero with interrupts masked.
                    // Only IRQ0 and the AP wake are unmasked, and both gates
                    // return to ring zero.
                    unsafe { x86::wait_for_interrupt() };
                }
                crate::ap::loans::set_bsp_idle(false);
            }
        }
    }
}

/// Leave the BSP's current task, if any: switch to the bootstrap root and
/// release the task's execution.
fn leave_current() {
    let cpu = this_cpu();
    if with_runtime(|runtime| runtime.current(cpu).is_some()) {
        enter_bootstrap_root();
        with_runtime_mut(|runtime| runtime.release_current(cpu));
    }
}

/// # Safety
/// Call on the BSP with no live tasks, the bootstrap root active, the TSS
/// installed and interrupts masked.
pub unsafe fn start(
    serial: &mut Serial,
    mut programs: Programs,
    program: Program,
    count: usize,
) -> ! {
    assert!(
        RUNTIME.with(this_cpu(), |slot| slot.0.is_none()),
        "a program is already running"
    );
    let mut tasks = slots::Tasks::new();
    #[cfg(feature = "serial-console")]
    let recycled = programs.allocator.recycled_frames();
    let template = match program {
        Program::Demo => &programs.template,
        #[cfg(feature = "serial-console")]
        Program::Increment(_) => {
            assert_eq!(count, 2);
            &programs.template
        }
        #[cfg(feature = "serial-console")]
        Program::Launcher | Program::Init => {
            assert_eq!(count, 1);
            &programs.template
        }
        #[cfg(feature = "serial-console")]
        Program::Buffers => {
            assert_eq!(count, 1);
            programs.hello.as_ref().expect("missing hello ELF template")
        }
        #[cfg(feature = "serial-console")]
        Program::Shell => {
            assert_eq!(count, 1);
            programs
                .ramfs
                .and_then(crate::ram_programs::RamPrograms::shell)
                .expect("missing shell ELF")
        }
        #[cfg(feature = "serial-console")]
        Program::Desktop => {
            assert_eq!(count, 1);
            // The session's init starts the desktop server as its child.
            programs
                .ramfs
                .and_then(crate::ram_programs::RamPrograms::session)
                .expect("missing desktop session ELF")
        }
        #[cfg(feature = "serial-console")]
        Program::Domains
        | Program::Tenants
        | Program::Cpu
        | Program::Namespaces
        | Program::Disk
        | Program::Io => {
            assert_eq!(count, 1);
            programs
                .ramfs
                .and_then(crate::ram_programs::RamPrograms::domains)
                .expect("missing domains ELF")
        }
        #[cfg(feature = "serial-console")]
        Program::Manager => {
            assert_eq!(count, 1);
            programs
                .ramfs
                .and_then(crate::ram_programs::RamPrograms::manager)
                .expect("missing manager ELF")
        }
        Program::Hello => {
            assert_eq!(count, 1);
            programs.hello.as_ref().expect("missing hello ELF template")
        }
    };
    #[cfg(feature = "serial-console")]
    let owned = count * template.owned_frames();
    #[cfg(feature = "serial-console")]
    let stack = startup_stack(program);
    #[cfg(not(feature = "serial-console"))]
    let stack = None;
    for slot in 0..count {
        tasks.task_mut(slot).authority = authority::initial(program, slot);
        tasks.task_mut(slot).space = Some(
            template
                .allocate_with_stack(
                    &mut programs.allocator,
                    &mut programs.window,
                    stack.as_ref(),
                )
                .expect("cannot create task"),
        );
    }
    #[cfg(feature = "serial-console")]
    writeln!(
        serial,
        "{} frames: {} reused",
        program.frame_label(),
        recycled - programs.allocator.recycled_frames()
    )
    .unwrap();
    let active_pairs = if program.uses_services() {
        count / 2
    } else {
        0
    };
    // SAFETY: No task or old saved frame is live. Bootstrap execution serializes IPC reset.
    unsafe { ipc::reset(active_pairs) };
    assert!(
        slots::Tasks::queue_is_empty(),
        "a run queue outlived its program"
    );
    for index in (1..TASK_COUNT).filter(|&index| is_client(index)) {
        if let Some(entry) = tasks.space(index).map(|task| task.entry) {
            tasks.set_runnable(index, task_context(entry, index));
        }
    }
    let multi = tasks.space(2).is_some();
    // The domain supervisor's capability table comes after its address
    // space (ADR 0100).
    #[cfg(feature = "serial-console")]
    let (domains, table_frames) = domains::State::new(program, &mut tasks, &mut programs);
    // No task can execute before the runtime is published. Build it in its
    // slot: the runtime is about half the BSP's stack, which must not hold
    // copies of it.
    RUNTIME.reset_counts();
    crate::ap::loans::reset();
    let mut slot = RUNTIME.lock(this_cpu());
    assert!(slot.0.is_none());
    slot.0 = Some(Runtime {
        programs,
        program,
        #[cfg(feature = "serial-console")]
        expected_returned_frames: recycled.max(owned) + table_frames,
        #[cfg(feature = "serial-console")]
        children: children::Children::new(),
        #[cfg(feature = "serial-console")]
        buffers: buffers::Buffers::new(),
        #[cfg(feature = "serial-console")]
        mailboxes: mailboxes::Mailboxes::new(),
        #[cfg(feature = "serial-console")]
        display_owner: None,
        #[cfg(feature = "serial-console")]
        storage: crate::storage::Storage::new(),
        #[cfg(feature = "serial-console")]
        vfs: nova_abi::vfs::Handles::new(),
        #[cfg(feature = "serial-console")]
        domains,
        tasks,
        current: [None; MAX_CPUS],
        waiting_ipc: [const { None }; TASK_COUNT],
        services: [const { ServiceState::Ready }; SERVICE_COUNT],
        retired_services: [None; SERVICE_COUNT],
        clients_clean: true,
    });
    drop(slot);
    crate::ap::observer::start();
    // SAFETY: The IRQ gates are installed and the BSP keeps IF clear in ring zero.
    // All returning user entries preserve the legacy FP state.
    unsafe {
        x86::enable_user_floating_point();
        // No task runs yet and PIT channel 2 has no other user.
        crate::cputime::calibrate(serial);
        x86::start_timer();
    }
    crate::cputime::begin_program();
    #[cfg(feature = "serial-console")]
    diskio::begin_program();
    writeln!(serial, "Scheduler: PIT IRQ0 at {} Hz", x86::TIMER_HZ).unwrap();
    if multi {
        for index in 1..TASK_COUNT {
            report_task(serial, index);
        }
    }
    launch(serial, 0)
}

/// Read the runtime under the kernel lock. `access` must not reach the
/// runtime again: the lock panics on a nested acquisition.
fn with_runtime<T>(access: impl FnOnce(&Runtime) -> T) -> T {
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::WAIT);
    RUNTIME.with(this_cpu(), |slot| {
        #[cfg(feature = "benchmark")]
        drop(wait);
        #[cfg(feature = "benchmark")]
        let _hold = metrics::Timer::new(metrics::HOLD);
        let _objects = ObjectView::enter();
        access(slot.0.as_ref().expect("missing task runtime"))
    })
}

/// Change the runtime under the kernel lock, under the same rule.
fn with_runtime_mut<T>(access: impl FnOnce(&mut Runtime) -> T) -> T {
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::WAIT);
    RUNTIME.with(this_cpu(), |slot| {
        #[cfg(feature = "benchmark")]
        drop(wait);
        #[cfg(feature = "benchmark")]
        let _hold = metrics::Timer::new(metrics::HOLD);
        let _objects = ObjectView::enter();
        access(slot.0.as_mut().expect("missing task runtime"))
    })
}

/// The object-page unmap count the BSP's translations reflect, and how
/// often the BSP flushed stale ones. Only the BSP uses them, under the
/// kernel lock (ADR 0119).
#[cfg(feature = "serial-console")]
static BSP_OBJECT_VIEW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "serial-console")]
static BSP_OBJECT_FLUSHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The BSP's view of object pages while it holds the kernel lock. Taking it
/// flushes translations of pages that an AP unmapped since the BSP last
/// held the lock. Dropping it records the count, since the BSP's own unmaps
/// flushed its own translations.
struct ObjectView;

impl ObjectView {
    fn enter() -> Self {
        #[cfg(feature = "serial-console")]
        {
            use core::sync::atomic::Ordering;
            if crate::paging::object_unmaps() != BSP_OBJECT_VIEW.load(Ordering::Relaxed) {
                // SAFETY: The BSP is in ring zero with interrupts masked and
                // PCID and global pages off. Reloading the active root keeps
                // every mapping and drops every cached translation.
                unsafe { x86::switch_root(x86::active_root()) };
                BSP_OBJECT_FLUSHES.fetch_add(1, Ordering::Relaxed);
            }
        }
        Self
    }
}

impl Drop for ObjectView {
    fn drop(&mut self) {
        #[cfg(feature = "serial-console")]
        BSP_OBJECT_VIEW.store(
            crate::paging::object_unmaps(),
            core::sync::atomic::Ordering::Relaxed,
        );
    }
}

/// A consistent view of the runtime that a CPU checked under the kernel lock.
pub(crate) struct RuntimeView {
    pub live: usize,
    pub runnable: usize,
}

/// Check the runtime's scheduling invariants on CPU `cpu` under the kernel
/// lock, if a program is running. `enter` runs first under the lock: a CPU
/// that reads task records in kernel object pages flushes its stale
/// translations there, since unmapping such a page invalidates only the
/// BSP's.
pub(crate) fn check_runtime(
    cpu: usize,
    enter: impl FnOnce(),
) -> Option<Result<RuntimeView, &'static str>> {
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::WAIT);
    RUNTIME.with(cpu, |slot| {
        #[cfg(feature = "benchmark")]
        drop(wait);
        #[cfg(feature = "benchmark")]
        let _hold = metrics::Timer::new(metrics::HOLD);
        enter();
        slot.0.as_ref().map(Runtime::check)
    })
}

/// Queue the task that AP `cpu` returned after a lent slice, under the
/// kernel lock. `enter` runs first under the lock, as in `check_runtime`.
pub(crate) fn settle_loan(cpu: usize, again: bool, enter: impl FnOnce()) {
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::WAIT);
    RUNTIME.with(cpu, |slot| {
        #[cfg(feature = "benchmark")]
        drop(wait);
        #[cfg(feature = "benchmark")]
        let _hold = metrics::Timer::new(metrics::HOLD);
        enter();
        // The runtime recalls every lent task before its program ends.
        if let Some(runtime) = slot.0.as_mut() {
            runtime.roll_cpu_period();
            runtime.tasks.settle_loan(cpu, again);
        }
    });
}

/// Serve on AP `cpu` the system call in `context` of task `slot`, which is
/// lent to that AP, if the call needs nothing but the runtime: a mailbox
/// send, receive or wait, or a yield. Poll the kernel lock until it is
/// free, and give up when `wanted` says that its holder is recalling the
/// task. Run `enter` once the lock is held. Return how the served call goes
/// on, or `None` to restart the call on the BSP (ADR 0113, ADR 0114).
#[cfg(feature = "serial-console")]
pub(crate) fn serve_lent_call(
    cpu: usize,
    slot: usize,
    context: &mut x86::UserContext,
    wanted: impl Fn() -> bool,
    enter: impl FnOnce(),
) -> Option<Served> {
    use nova_abi::user::{
        TASK_DOMAIN_MEMORY, TASK_DOMAIN_QUERY, TASK_DOMAIN_QUOTAS, TASK_DOMAIN_RELEASE,
        TASK_HEAP_GROW, TASK_HEAP_SHRINK, TASK_MAILBOX_CREATE, TASK_MAILBOX_DESTROY,
        TASK_MAILBOX_GRANT, TASK_MAILBOX_RECEIVE, TASK_MAILBOX_SEND, TASK_MAILBOX_WAIT, TASK_YIELD,
    };
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_MAILBOX_SEND
            | TASK_MAILBOX_RECEIVE
            | TASK_MAILBOX_WAIT
            | TASK_YIELD
            | TASK_HEAP_GROW
            | TASK_HEAP_SHRINK
            | TASK_MAILBOX_CREATE
            | TASK_MAILBOX_GRANT
            | TASK_MAILBOX_DESTROY
            | TASK_DOMAIN_QUERY
            | TASK_DOMAIN_MEMORY
            | TASK_DOMAIN_QUOTAS
            | TASK_DOMAIN_RELEASE
    ) {
        return None;
    }
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::AP_WAIT);
    let mut guard = loop {
        if let Some(guard) = RUNTIME.try_lock(cpu) {
            break guard;
        }
        if wanted() {
            return None;
        }
        core::hint::spin_loop();
    };
    #[cfg(feature = "benchmark")]
    drop(wait);
    #[cfg(feature = "benchmark")]
    let _hold = metrics::Timer::new(metrics::HOLD);
    enter();
    let runtime = guard.0.as_mut()?;
    // A lent task stays lent until the lock holder takes it back, and this
    // AP has not returned it.
    assert!(
        runtime.tasks.is_lent_to(slot, cpu),
        "an AP served a task it does not hold"
    );
    if operation == TASK_YIELD {
        // The programs whose tasks may yield on the BSP; see
        // `nova_task_control_handler`.
        if !matches!(
            runtime.program,
            Program::Init
                | Program::Buffers
                | Program::Desktop
                | Program::Domains
                | Program::Tenants
                | Program::Cpu
                | Program::Namespaces
                | Program::Disk
                | Program::Io
                | Program::Manager
        ) {
            return None;
        }
        context.set_status(nova_abi::user::TASK_OK);
        context.set_value(0);
        return Some(Served::Yield);
    }
    if matches!(operation, TASK_HEAP_GROW | TASK_HEAP_SHRINK) {
        serve_heap(runtime, context, cpu, slot);
        return Some(Served::Heap);
    }
    if domains::serve(runtime, context, slot) {
        return Some(Served::Object);
    }
    if matches!(operation, TASK_MAILBOX_CREATE | TASK_MAILBOX_DESTROY) {
        let task_root = runtime
            .tasks
            .space(slot)
            .expect("a lent task is live")
            .root();
        let unmaps = crate::paging::object_unmaps();
        // SAFETY: The AP is in ring zero with interrupts masked. The
        // bootstrap root maps its code, stack and data, and the frame
        // window that zeroes and scrubs record pages. The task's root stays
        // pinned on this AP, since its tables do not change.
        unsafe { x86::switch_root(runtime.programs.kernel_root) };
        mailboxes::serve_object(runtime, context, slot);
        crate::ap::loans::note_object_unmaps(crate::paging::object_unmaps() - unmaps);
        // SAFETY: The task's root is pinned on this AP and maps its stack.
        unsafe { x86::switch_root(task_root) };
        return Some(Served::Object);
    }
    if operation == TASK_MAILBOX_GRANT {
        mailboxes::serve_object(runtime, context, slot);
        return Some(Served::Object);
    }
    if mailboxes::serve(runtime, context, slot) {
        Some(Served::Wait)
    } else {
        Some(Served::Resume)
    }
}

/// Retire on AP `cpu` the lent child `slot` whose slice executed its exit
/// with `context`, if the runtime can end it there: a child of a domain
/// supervisor without a TCP stream. Poll the kernel lock as for calls, and
/// give up when `wanted` says that its holder recalls the task. Run `enter`
/// once the lock is held. Return false to restart the exit on the BSP
/// (ADR 0120).
#[cfg(feature = "serial-console")]
pub(crate) fn serve_lent_exit(
    cpu: usize,
    slot: usize,
    context: &x86::UserContext,
    wanted: impl Fn() -> bool,
    enter: impl FnOnce(),
) -> bool {
    use nova_abi::user::{TASK_EXITED, TASK_FAILED};
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::AP_WAIT);
    let mut guard = loop {
        if let Some(guard) = RUNTIME.try_lock(cpu) {
            break guard;
        }
        if wanted() {
            return false;
        }
        core::hint::spin_loop();
    };
    #[cfg(feature = "benchmark")]
    drop(wait);
    #[cfg(feature = "benchmark")]
    let _hold = metrics::Timer::new(metrics::HOLD);
    enter();
    let Some(runtime) = guard.0.as_mut() else {
        return false;
    };
    assert!(
        runtime.tasks.is_lent_to(slot, cpu),
        "an AP served a task it does not hold"
    );
    if !runtime.program.supervises_domains()
        || slot == children::PARENT_SLOT
        || children::holds_stream(runtime, slot)
    {
        return false;
    }
    let space = runtime.tasks.space(slot).expect("a lent task is live");
    let root = space.root();
    // SAFETY: The AP is in ring zero with interrupts masked. The bootstrap
    // root maps its code, stack and data, and the frame window.
    unsafe { x86::switch_root(runtime.programs.kernel_root) };
    // SAFETY: CR3 names the bootstrap root and flushed the task's
    // translations. The task never runs again, so its execution goes too.
    assert!(unsafe { space.unpin_after_switch(cpu) } && space.release_execution(cpu));
    runtime.tasks.consume_loan(slot, cpu);
    let status = context.operation();
    let clean = status == 0;
    // SAFETY: The AP is in ring zero with interrupts masked, and formatted
    // writes hold COM1's transmit lock on any CPU.
    let mut serial = unsafe { Serial::use_initialized() };
    writeln!(
        serial,
        "Task {} exit: CPL=3 CR3=0x{root:x} status={status} rsp0=verified",
        slot + 1
    )
    .unwrap();
    let unmaps = crate::paging::object_unmaps();
    let completion = children::Completion {
        outcome: if clean { TASK_EXITED } else { TASK_FAILED },
        detail: status,
    };
    children::finish_on_ap(runtime, &mut serial, slot, clean, completion);
    crate::ap::loans::note_object_unmaps(crate::paging::object_unmaps() - unmaps);
    true
}

/// Retire task `slot`, which exited on the AP that holds the kernel lock,
/// on the bootstrap root (ADR 0120).
#[cfg(feature = "serial-console")]
fn retire_on_ap(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    let kernel_root = runtime.programs.kernel_root;
    // No CPU slot of an AP holds a current task; `retire` checks that no
    // CPU runs it.
    retire(runtime, serial, BOOTSTRAP_CPU_SLOT, slot, kernel_root);
}

/// Serve a heap growth or shrink of task `slot`, lent to AP `cpu`, which
/// holds the kernel lock (ADR 0117). The frame window is used under the
/// lock only, so any CPU may map it: each mapping invalidates the window's
/// page on the CPU that maps it.
#[cfg(feature = "serial-console")]
fn serve_heap(runtime: &mut Runtime, context: &mut x86::UserContext, cpu: usize, slot: usize) {
    let kernel_root = runtime.programs.kernel_root;
    let space = runtime.tasks.space(slot).expect("a lent task is live");
    let task_root = space.root();
    // SAFETY: The AP is in ring zero with interrupts masked. The bootstrap
    // root maps its code, stack and data, and the frame window.
    unsafe { x86::switch_root(kernel_root) };
    // SAFETY: CR3 now names the bootstrap root and flushed the task's
    // translations. The AP keeps the task's execution; only the pin goes,
    // so that its tables may change.
    assert!(unsafe { space.unpin_after_switch(cpu) });
    let result = resize_heap(
        runtime,
        slot,
        context.operation(),
        context.first_argument(),
        Some(cpu),
    );
    let space = runtime.tasks.space(slot).expect("a lent task is live");
    assert!(
        space.pin_on(cpu),
        "the lent task's root cannot be entered again"
    );
    // SAFETY: The AP pinned the task's root again, and the root maps the
    // AP's stack. A shrink's unmapped pages left no translation: the switch
    // away flushed them.
    unsafe { x86::switch_root(task_root) };
    match result {
        Ok(value) => {
            context.set_status(nova_abi::user::TASK_OK);
            context.set_value(value);
        }
        Err(status) => context.set_status(status),
    }
}

#[cfg(not(feature = "serial-console"))]
pub(crate) fn serve_lent_call(
    _cpu: usize,
    _slot: usize,
    _context: &mut x86::UserContext,
    _wanted: impl Fn() -> bool,
    _enter: impl FnOnce(),
) -> Option<Served> {
    None
}

/// How a lent task goes on after its AP served its call.
#[cfg_attr(not(feature = "serial-console"), expect(dead_code))]
pub(crate) enum Served {
    /// The slice goes on.
    Resume,
    /// A heap change was served, and the slice goes on (ADR 0117).
    Heap,
    /// A mailbox or domain object call was served, and the slice goes on
    /// (ADR 0119).
    Object,
    /// The task yielded, which ends the slice.
    Yield,
    /// The task waits on a mailbox, which ends the slice; its AP's return
    /// parks it (ADR 0114).
    Wait,
}

/// The kernel lock's uses since the current program started.
#[cfg(feature = "serial-console")]
pub(crate) fn lock_counts() -> nova_abi::smp::LockCounts {
    RUNTIME.counts()
}

impl Runtime {
    fn check(&self) -> Result<RuntimeView, &'static str> {
        let (live, runnable) = self.tasks.check_queue()?;
        for cpu in 0..MAX_CPUS {
            if let Some(index) = self.current(cpu) {
                let task = self.tasks.space(index).ok_or("a CPU runs a retired task")?;
                if task.execution_cpu() != Some(cpu) {
                    return Err("a CPU runs a task it does not own");
                }
            }
        }
        if (0..TASK_COUNT)
            .any(|index| self.waiting_ipc[index].is_some() && self.tasks.is_runnable(index))
        {
            return Err("a task waiting for IPC is runnable");
        }
        Ok(RuntimeView { live, runnable })
    }
}

pub fn has_service_access() -> bool {
    with_runtime(|runtime| runtime.program.uses_services())
}

#[cfg(feature = "serial-console")]
pub fn route_child_ipc(task: usize, context: &mut x86::UserContext) -> bool {
    if with_runtime(|runtime| {
        runtime
            .authority(task)
            .contains(authority::Authority::CHILD_IPC)
    }) {
        children::ipc(task, context);
        true
    } else {
        false
    }
}

/// Whether task `index` may write to the console.
fn console_allowed(index: usize) -> bool {
    with_runtime(|runtime| {
        runtime
            .authority(index)
            .contains(authority::Authority::CONSOLE_OUTPUT)
    })
}

/// Print one accepted console byte on COM1 and the screen console, with a
/// newline as CR LF. The caller runs in a system-call gate, which masks
/// interrupts on the BSP that owns both devices.
fn emit_console_byte(byte: u8) -> Result<(), core::fmt::Error> {
    // SAFETY: The gate masks interrupts on the BSP, which owns COM1. COM1
    // was configured at boot. Leave its FIFOs intact during byte writes.
    emit_console_byte_to(&mut unsafe { Serial::use_initialized() }, byte)
}

fn emit_console_byte_to(serial: &mut Serial, byte: u8) -> Result<(), core::fmt::Error> {
    let mut encoded = [0; 4];
    let text = if byte == b'\n' {
        "\r\n"
    } else {
        char::from(byte).encode_utf8(&mut encoded)
    };
    #[cfg(feature = "serial-console")]
    crate::console::mirror(text);
    serial.write_str(text)
}

#[unsafe(no_mangle)]
extern "C" fn nova_console_write_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (index, _) = current_task((context as *mut x86::UserContext).addr() as u64);
    if !console_allowed(index) {
        context.set_status(DENIED);
        return;
    }
    let byte = context.first_argument();
    // The shell itself may erase a character.
    #[cfg(feature = "serial-console")]
    let shell_edit = byte == 8
        && with_runtime(|runtime| {
            runtime
                .authority(index)
                .contains(authority::Authority::SHELL)
        });
    #[cfg(not(feature = "serial-console"))]
    let shell_edit = false;
    if !shell_edit && nova_abi::user::console_byte(byte).is_none() {
        context.set_status(CONSOLE_INVALID_BYTE);
        return;
    }
    #[cfg(feature = "serial-console")]
    match children::capture_output(index, &[byte as u8]) {
        Some(true) => {
            context.set_status(OK);
            return;
        }
        Some(false) => {
            retry_later(context, index);
            return;
        }
        None => {}
    }
    let result = emit_console_byte(byte as u8);
    context.set_status(if result.is_ok() { OK } else { CONSOLE_IO_ERROR });
}

/// The length of `int imm8`, the instruction of every system call.
#[cfg(feature = "serial-console")]
const INT_IMM8_LENGTH: u64 = 2;

/// Let task `index` wait until its parent reads its captured output or
/// fills its input: its call executes again when it runs next, and the BSP
/// runs another task meanwhile. The parent stays runnable.
#[cfg(feature = "serial-console")]
fn retry_later(context: &mut x86::UserContext, index: usize) {
    context.set_instruction_pointer(context.instruction_pointer() - INT_IMM8_LENGTH);
    let next = with_runtime_mut(|runtime| {
        let next = runtime.take_next()?;
        runtime.tasks.set_runnable(index, *context);
        Some(next)
    });
    // With no other task ready, the write runs again at once.
    if let Some((_, root, next)) = next {
        switch_user_frame(context, root, next);
    }
}

/// Print `length` bytes from the caller's memory at `address` as one piece.
/// Validate every byte before printing any, so a rejected call prints
/// nothing. Return the number of bytes printed.
#[cfg(feature = "serial-console")]
fn console_write(index: usize, root: u64, address: u64, length: u64) -> Result<u64, u64> {
    use nova_abi::user::{CONSOLE_WRITE_MAX, TASK_BAD_ARGUMENT, TASK_DENIED};
    if !console_allowed(index) {
        return Err(TASK_DENIED);
    }
    let length = usize::try_from(length)
        .ok()
        .filter(|length| (1..=CONSOLE_WRITE_MAX).contains(length))
        .ok_or(TASK_BAD_ARGUMENT)?;
    let mut bytes = [0; CONSOLE_WRITE_MAX];
    let bytes = &mut bytes[..length];
    children::read_user(index, root, address, bytes)?;
    // A program of a nested parent writes to its parent's buffer
    // (docs/adr/kernel-session-parents.md), which also takes tabs and UTF-8
    // (docs/adr/gui-cyrillic.md). The serial console takes printable ASCII.
    let captured = children::captures_output(index);
    if bytes.iter().any(|&byte| {
        nova_abi::user::console_byte(u64::from(byte)).is_none()
            && !(captured && (byte == b'\t' || byte >= 0x80))
    }) {
        return Err(nova_abi::user::TASK_CONSOLE_INVALID_BYTE);
    }
    match children::capture_output(index, bytes) {
        Some(true) => return Ok(length as u64),
        Some(false) => return Err(children::RETRY),
        None => {}
    }
    // The gate keeps interrupts masked until it returns, so no kernel
    // report or other task's write on this CPU can enter between these
    // bytes, and the transmit lock keeps out other CPUs' reports.
    // SAFETY: The gate masks interrupts on the BSP. COM1 was configured at
    // boot.
    unsafe { Serial::use_initialized() }
        .transmit(|serial| {
            bytes
                .iter()
                .try_for_each(|&byte| emit_console_byte_to(serial, byte))
        })
        .map_err(|_| nova_abi::user::TASK_CONSOLE_ERROR)?;
    Ok(length as u64)
}

/// The resource manager's console input, without waiting: its tenants run
/// while it waits for a command (ADR 0131).
#[cfg(feature = "serial-console")]
fn poll_console(index: usize) -> Result<u64, u64> {
    let allowed = with_runtime(|runtime| {
        runtime.authority(index).contains(
            nova_abi::authority::Authority::MANAGER.union(nova_abi::authority::Authority::LEADER),
        )
    });
    if !allowed {
        return Err(nova_abi::user::TASK_DENIED);
    }
    // SAFETY: The BSP is in a user interrupt gate with interrupts masked,
    // and COM1 was configured at boot.
    let mut serial = unsafe { Serial::use_initialized() };
    match crate::console::poll_byte(&mut serial) {
        Some(Ok(byte)) => Ok(u64::from(byte)),
        Some(Err(_)) => Err(nova_abi::user::TASK_CONSOLE_ERROR),
        None => Err(nova_abi::user::TASK_EMPTY),
    }
}

#[unsafe(no_mangle)]
extern "C" fn nova_task_control_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (index, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    let operation = context.operation();
    // A call that may reach the data volume's device is admitted for the
    // period first, and charged after it is served (ADR 0130).
    #[cfg(feature = "serial-console")]
    let io = if diskio::gated(operation) {
        match diskio::admit(context, index) {
            Ok(domain) => Some((domain, crate::storage::device_sectors())),
            Err(()) => return,
        }
    } else {
        None
    };
    let result = match operation {
        nova_abi::user::TASK_HEAP_GROW | nova_abi::user::TASK_HEAP_SHRINK => Some(
            change_user_heap(index, root, operation, context.first_argument()),
        ),
        #[cfg(feature = "benchmark")]
        92 => Some(profile(index, context.first_argument())),
        nova_abi::user::TASK_SECURE_RANDOM => {
            Some(x86::secure_random().ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE))
        }
        nova_abi::user::TASK_CLOCK => Some(
            crate::cputime::clock_nanoseconds().ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE),
        ),
        nova_abi::user::TASK_UNIX_TIME => {
            // SAFETY: The BSP owns the RTC selector within this interrupt gate.
            Some(
                unsafe { nova_hal::rtc::unix_seconds() }
                    .ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE),
            )
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_READ_FILE
        | nova_abi::user::TASK_READ_FILE_AT
        | nova_abi::user::TASK_WRITE_FILE
        | nova_abi::user::TASK_WRITE_FILE_AT
        | nova_abi::user::TASK_REMOVE_FILE
        | nova_abi::user::TASK_RENAME_FILE => {
            let (packet, name_length) = context.arguments();
            Some(children::transfer_file(
                index,
                root,
                operation,
                packet,
                name_length,
                context.value(),
                context.fourth_argument(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_UDP_EXCHANGE | nova_abi::user::TASK_TCP_EXCHANGE => {
            let (packet, length) = context.arguments();
            Some(children::network_exchange(
                operation,
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_TCP_OPEN
        | nova_abi::user::TASK_TCP_CLOSE
        | nova_abi::user::TASK_TCP_FINISH
        | nova_abi::user::TASK_TCP_READ
        | nova_abi::user::TASK_TCP_WRITE => {
            let (packet, length) = context.arguments();
            Some(children::tcp_stream(
                operation,
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_STAGE_PACKAGE => {
            let (packet, length) = context.arguments();
            Some(children::stage_package(
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_CONSOLE_WRITE => {
            let (address, length) = context.arguments();
            match console_write(index, root, address, length) {
                Err(children::RETRY) => {
                    retry_later(context, index);
                    return;
                }
                result => Some(result),
            }
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_CONSOLE_POLL => Some(poll_console(index)),
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_READ_INPUT => {
            let (address, capacity) = context.arguments();
            match children::read_input(index, root, address, capacity) {
                Err(children::RETRY) => {
                    retry_later(context, index);
                    return;
                }
                result => Some(result),
            }
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_LIST_FILES => Some(children::list_files(
            index,
            root,
            context.first_argument(),
            context.value(),
        )),
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_TERMINAL_HISTORY => {
            let (packet, length) = context.arguments();
            Some(vfs::terminal_history(
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_DESKTOP_THEME => {
            let (action, value) = context.arguments();
            Some(vfs::desktop_theme(index, root, action, value))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_VFS_OPEN
        | nova_abi::user::TASK_VFS_READ
        | nova_abi::user::TASK_VFS_NEXT
        | nova_abi::user::TASK_VFS_CLOSE
        | nova_abi::user::TASK_VFS_CREATE
        | nova_abi::user::TASK_VFS_WRITE
        | nova_abi::user::TASK_VFS_SEEK
        | nova_abi::user::TASK_VFS_RENAME
        | nova_abi::user::TASK_VFS_REMOVE => {
            let (packet, length) = context.arguments();
            Some(vfs::control(
                index,
                root,
                operation,
                packet,
                length,
                context.value(),
            ))
        }
        _ => None,
    };
    #[cfg(feature = "serial-console")]
    if let Some((domain, before)) = io {
        diskio::charge(domain, before);
        if crate::storage::take_exhausted() && result.is_some_and(|r| r.is_err()) {
            context.set_status(nova_abi::user::TASK_BUSY);
            context.set_value(0);
            return;
        }
    }
    if let Some(result) = result {
        match result {
            Ok(value) => {
                context.set_status(nova_abi::user::TASK_OK);
                context.set_value(value);
            }
            Err(status) => {
                context.set_status(status);
                context.set_value(0);
            }
        }
        return;
    }
    #[cfg(feature = "serial-console")]
    {
        let program = with_runtime(|runtime| runtime.program);
        let operation = context.operation();
        if domains::control(context, index, root) || mailboxes::control(context, index, root) {
            return;
        }
        if matches!(
            program,
            Program::Init
                | Program::Buffers
                | Program::Desktop
                | Program::Domains
                | Program::Tenants
                | Program::Cpu
                | Program::Namespaces
                | Program::Disk
                | Program::Io
                | Program::Manager
        ) && operation == nova_abi::user::TASK_YIELD
        {
            children::yield_task(context, index);
            return;
        }
        if operation == nova_abi::user::TASK_DISPLAY_ATTACH {
            // SAFETY: The BSP is in a user interrupt gate with interrupts masked.
            let mut serial = unsafe { Serial::use_initialized() };
            let (status, value, detail) = match display::attach(&mut serial, index, root) {
                Ok((address, description)) => (nova_abi::user::TASK_OK, address, description),
                Err(status) => (status, 0, 0),
            };
            context.set_status(status);
            context.set_value(value);
            context.set_auxiliary_value(detail);
            return;
        }
        if operation == nova_abi::user::TASK_INPUT_READ {
            let (status, value) = match display::read_input(index) {
                Ok(event) => (nova_abi::user::TASK_OK, event),
                Err(status) => (status, 0),
            };
            context.set_status(status);
            context.set_value(value);
            return;
        }
        if operation == nova_abi::user::TASK_BUFFER_QUERY {
            let reply = buffers::query(index, context.first_argument());
            let (status, value, detail) = match reply {
                Ok((address, detail)) => (nova_abi::user::TASK_OK, address, detail),
                Err(status) => (status, 0, 0),
            };
            context.set_status(status);
            context.set_value(value);
            context.set_auxiliary_value(detail);
            return;
        }
        // A program's first task and the desktop's Terminal hold this
        // authority (docs/adr/kernel-session-parents.md).
        if with_runtime(|runtime| {
            runtime
                .authority(index)
                .contains(authority::Authority::CHILDREN)
        }) {
            children::control(context, root, index);
            return;
        }
    }
    context.set_status(nova_abi::user::TASK_DENIED);
    context.set_value(0);
}

fn change_user_heap(index: usize, user_root: u64, operation: u64, pages: u64) -> Result<u64, u64> {
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| resize_heap(runtime, index, operation, pages, None));
    switch_tracked_root(user_root);
    result
}

/// The address space of task `index` for a heap change: on the BSP, after
/// calling the task back if it is lent; on the AP `cpu` the task is lent
/// to, as it is (ADR 0117).
fn heap_space(
    tasks: &mut slots::Tasks,
    index: usize,
    lent_to: Option<usize>,
) -> &mut TaskAddressSpace {
    match lent_to {
        #[cfg(feature = "serial-console")]
        Some(cpu) => tasks.lent_space_mut(index, cpu),
        _ => tasks.space_mut(index),
    }
    .expect("heap caller must be live")
}

/// Grow or shrink the heap of task `index` by `pages`, under the bootstrap
/// root that maps the frame window, with the task's root pinned nowhere.
/// `lent_to` names the AP that serves the call of its lent task.
fn resize_heap(
    runtime: &mut Runtime,
    index: usize,
    operation: u64,
    pages: u64,
    lent_to: Option<usize>,
) -> Result<u64, u64> {
    {
        let programs = &mut runtime.programs;
        let task = heap_space(&mut runtime.tasks, index, lent_to);
        #[cfg(feature = "serial-console")]
        let before = task.allocated_frames() as u64;
        if operation == nova_abi::user::TASK_HEAP_SHRINK {
            let result = task.shrink_heap(pages, &mut programs.allocator, &mut programs.window);
            // The heap's frames leave the task's domain with it.
            #[cfg(feature = "serial-console")]
            {
                let after = task.allocated_frames() as u64;
                runtime
                    .domains
                    .shrink(&mut runtime.tasks, index, before - after);
            }
            return result;
        }
        // The heap grows by its pages and the tables they add, which the
        // domain must admit first; nothing else bounds it (ADR 0106).
        #[cfg(feature = "serial-console")]
        let admitted = {
            let frames = task
                .heap_growth(pages)
                .ok_or(nova_abi::user::TASK_BAD_ARGUMENT)?;
            runtime.domains.admit(
                nova_abi::domains::Resource::Frames,
                domains::domain_of(&runtime.tasks, index),
                frames,
            )?;
            frames
        };
        let task = heap_space(&mut runtime.tasks, index, lent_to);
        #[cfg(feature = "serial-console")]
        let recycled = programs.allocator.recycled_frames();
        let result = task.grow_heap(pages, &mut programs.allocator, &mut programs.window);
        #[cfg(feature = "serial-console")]
        {
            let after = task.allocated_frames() as u64;
            // The admission covered exactly the frames a growth takes.
            assert!(
                result.is_err() || after - before == admitted,
                "heap growth took frames its domain did not admit"
            );
            let returned = programs.allocator.recycled_frames();
            runtime.expected_returned_frames += if result.is_ok() {
                (after - before) as usize - (recycled - returned)
            } else {
                returned - recycled
            };
            // Every frame the heap gained is charged to the task's domain.
            runtime
                .domains
                .grow(&mut runtime.tasks, index, after - before);
        }
        result
    }
}

/// The argument vector of a program's first task, if it has one: the
/// supervisor's scale scenario is the domain supervisor with the argument
/// `tenants`, and its CPU scenario with `cpu`.
#[cfg(feature = "serial-console")]
fn startup_stack(program: Program) -> Option<nova_abi::args::InitialStack> {
    match program {
        Program::Tenants => nova_abi::args::InitialStack::build("domains", b"tenants"),
        Program::Cpu => nova_abi::args::InitialStack::build("domains", b"cpu"),
        Program::Namespaces => nova_abi::args::InitialStack::build("domains", b"namespaces"),
        Program::Disk => nova_abi::args::InitialStack::build("domains", b"disk"),
        Program::Io => nova_abi::args::InitialStack::build("domains", b"io"),
        _ => None,
    }
}

fn task_context(entry: u64, index: usize) -> x86::UserContext {
    x86::UserContext::initial(entry, STACK_TOP, (index + 1) as u64, ipc::generation(index))
}

fn report_task(serial: &mut Serial, index: usize) -> (u64, u64) {
    let (root, frame, data, entry) = with_runtime(|runtime| {
        let task = runtime
            .tasks
            .space(index)
            .expect("missing task address space");
        (
            task.root(),
            task.stack_frame(),
            task.data_frame(),
            task.entry,
        )
    });
    let id = index + 1;
    writeln!(
        serial,
        "Task {id}: CR3=0x{root:x} frame=0x{frame:x} data=0x{data:x} entry=0x{entry:x} stack=0x{STACK_TOP:x}"
    )
    .unwrap();
    (root, entry)
}

fn launch(serial: &mut Serial, index: usize) -> ! {
    let (root, entry) = report_task(serial, index);
    let context = task_context(entry, index);
    #[cfg(feature = "serial-console")]
    let context = match (index, with_runtime(|runtime| runtime.program)) {
        (0, Program::Increment(value)) => {
            context.with_startup_argument(nova_abi::user::INCREMENT_MODE, value)
        }
        (0, Program::Launcher) => context.with_startup_argument(nova_abi::user::LAUNCHER_MODE, 0),
        (0, Program::Init) => context.with_startup_argument(nova_abi::user::INIT_MODE, 0),
        (0, Program::Buffers) => context.with_startup_argument(nova_abi::user::BUFFERS_MODE, 0),
        // A Rust process without an argument vector expects a zero RSI.
        (0, Program::Desktop | Program::Domains | Program::Manager) => {
            context.with_startup_argument(0, 0)
        }
        // The scale and CPU scenarios' supervisor starts with its argument
        // vector on its stack (ADR 0105).
        (
            0,
            program @ (Program::Tenants
            | Program::Cpu
            | Program::Namespaces
            | Program::Disk
            | Program::Io),
        ) => {
            let stack = startup_stack(program).expect("the scenario has arguments");
            x86::UserContext::initial(entry, stack.pointer(), 1, 0)
                .with_startup_argument(0, stack.argv())
        }
        _ => context,
    };
    resume_task(root, &context)
}

fn switch_user_frame(context: &mut x86::UserContext, root: u64, next: x86::UserContext) {
    *context = next;
    schedule_root(root);
}

fn resume_task(root: u64, context: &x86::UserContext) -> ! {
    schedule_root(root);
    // SAFETY: The context belongs to this live task. The tracked switch
    // already loaded its root, with the kernel stack preserved and IF masked.
    unsafe { x86::resume_user(context) }
}

fn schedule_root(root: u64) {
    let cpu = this_cpu();
    with_runtime_mut(|runtime| {
        let index = runtime.index_for_root(root);
        let incoming = runtime.task(index);
        if runtime.current(cpu) == Some(index) {
            load_tracked_root(runtime, cpu, Some(incoming));
            return;
        }
        assert!(
            incoming.claim_execution(cpu),
            "task execution already owned"
        );
        load_tracked_root(runtime, cpu, Some(incoming));
        runtime.release_current(cpu);
        runtime.current[cpu] = Some(u16::try_from(index).expect("task slot out of range"));
    });
}

fn switch_tracked_root(root: u64) {
    let cpu = this_cpu();
    with_runtime(|runtime| {
        let incoming = (root != runtime.programs.kernel_root).then(|| {
            let task = runtime.task(runtime.current(cpu).expect("no current task"));
            assert_eq!(task.root(), root);
            task
        });
        load_tracked_root(runtime, cpu, incoming);
    });
}

/// Switch CPU `cpu`, the caller, to `incoming`'s root or the kernel root,
/// keeping the pins of the outgoing and incoming tasks exact.
fn load_tracked_root(runtime: &Runtime, cpu: usize, incoming: Option<&TaskAddressSpace>) {
    // SAFETY: The CPU runs these transitions in ring zero with IF masked.
    let previous = unsafe { x86::active_root() };
    let kernel_root = runtime.programs.kernel_root;
    let root = incoming.map_or(kernel_root, TaskAddressSpace::root);
    let outgoing = (previous != kernel_root).then(|| {
        let task = runtime.task(runtime.current(cpu).expect("no current task"));
        assert_eq!(task.root(), previous);
        task
    });
    if let Some(task) = incoming {
        assert_eq!(task.execution_cpu(), Some(cpu));
        if previous != root {
            assert!(task.pin_on(cpu), "task root cannot be entered");
        }
    }
    // SAFETY: Both known roots preserve the supervisor stack and PCID and
    // global pages are disabled. The outgoing pin stays set through MOV CR3.
    unsafe { x86::switch_root(root) };
    if previous != root
        && let Some(task) = outgoing
    {
        // SAFETY: CR3 now names the new root and has flushed this CPU.
        assert!(unsafe { task.unpin_after_switch(cpu) });
    }
}

pub fn block_for_ipc(
    task: usize,
    mailbox: usize,
    context: &mut x86::UserContext,
    serial: &mut Serial,
) -> bool {
    let Some((root, next)) = with_runtime_mut(|runtime| {
        let peer = runtime.take_runnable(peer(task))?;
        assert!(runtime.waiting_ipc[task].is_none() && !runtime.tasks.is_runnable(task));
        runtime.waiting_ipc[task] = Some(IpcWait {
            mailbox,
            context: *context,
        });
        Some(peer)
    }) else {
        return false;
    };
    writeln!(serial, "IPC wait: task={} mailbox={mailbox}", task + 1).unwrap();
    switch_user_frame(context, root, next);
    true
}

pub fn wake_ipc(task: usize, mailbox: usize, receive: impl FnOnce() -> Reply) -> Option<Reply> {
    with_runtime_mut(|runtime| {
        let mut waiter = runtime.waiting_ipc[task].take_if(|wait| wait.mailbox == mailbox)?;
        let record = runtime.tasks.task(task);
        assert!(record.space.is_some() && !runtime.tasks.is_runnable(task));
        // The callback consumes the ready word or observes closure from this mailbox.
        let reply = receive();
        assert!(matches!(reply.status, OK | CLOSED));
        waiter.context.set_ipc_reply(reply);
        runtime.tasks.set_runnable(task, waiter.context);
        Some(reply)
    })
}

/// A PIT tick that found the BSP idle between tasks, in ring zero. The
/// idle loop checks the runtime again when it returns (ADR 0116).
#[unsafe(no_mangle)]
extern "C" fn nova_idle_timer_handler() {
    // SAFETY: This ring-zero interrupt gate masks interrupts and handles IRQ0.
    unsafe { x86::acknowledge_timer() };
    crate::ap::loans::note_idle_tick();
}

#[unsafe(no_mangle)]
extern "C" fn nova_timer_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (current, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    // SAFETY: This ring-zero interrupt gate masks interrupts and handles IRQ0.
    unsafe { x86::acknowledge_timer() };

    let (next, offered, throttled) = with_runtime_mut(|runtime| {
        // The tick charges the running task first, so that the limits see
        // its time before the next task is chosen (ADR 0122).
        runtime.task(current).charge_running(BOOTSTRAP_CPU_SLOT);
        runtime.roll_cpu_period();
        // An entitled task yields the BSP at a tick only to another
        // entitled task (ADR 0123), and an ordinary one only to a task
        // that it does not run before by weight (ADR 0124).
        let next = runtime.take_next_for(Some(current));
        // A task whose domain reached its CPU limit stops at the tick even
        // when nothing else waits (ADR 0122).
        let throttled = next.is_none() && runtime.task(current).over_cpu_limit();
        if next.is_some() || throttled {
            let waiting = current < TASK_COUNT && runtime.waiting_ipc[current].is_some();
            assert!(!waiting);
            runtime.tasks.set_runnable(current, *context);
        }
        // Each tick offers runnable tasks to idle APs (ADR 0112).
        (next, runtime.tasks.lend(), throttled)
    });
    crate::ap::loans::wake(offered);
    if throttled {
        // The BSP runs another task, or idles until one is runnable.
        let (_, next_root, next) =
            next_for_bsp().expect("a throttled task keeps the program alive");
        switch_user_frame(context, next_root, next);
        return;
    }
    let Some((next_task, next_root, next)) = next else {
        // A tick hands an ordinary task the BSP ran to an AP.
        #[cfg(feature = "serial-console")]
        hand_off_current(context, current);
        return;
    };
    if cfg!(feature = "scheduler-probe") {
        // SAFETY: The timer gate is executing on the sole CPU with interrupts masked.
        let mut serial = unsafe { Serial::init() };
        writeln!(
            serial,
            "Timer switch: from={} to={} root=0x{root:x} next=0x{next_root:x} rip=0x{:x}",
            current + 1,
            next_task + 1,
            context.instruction_pointer()
        )
        .unwrap();
    }
    switch_user_frame(context, next_root, next);
}

#[unsafe(no_mangle)]
extern "C" fn nova_run_service_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (index, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    let group = service_group(index);
    let service = peer(index);
    let (ready, finished) = with_runtime(|runtime| {
        (
            matches!(runtime.services[group], ServiceState::Ready),
            matches!(runtime.services[group], ServiceState::Finished),
        )
    });
    // SAFETY: The caller came through an interrupt gate on the sole active CPU.
    let mut serial = unsafe { Serial::init() };
    let service_access = has_service_access();
    if service_access
        && is_client(index)
        && context.operation() == RESTART
        && finished
        && ipc::generation(index) == 1
    {
        let generation = restart_service(&mut serial, root, service);
        with_runtime_mut(|runtime| runtime.services[group] = ServiceState::Ready);
        context.set_status(OK);
        context.set_value(generation);
        return;
    }
    if !service_access
        || !is_client(index)
        || !ready
        || !matches!(context.operation(), DISPATCH | START_ASYNC)
    {
        context.set_status(DENIED);
        writeln!(serial, "Service dispatch: denied task={}", index + 1).unwrap();
        return;
    }

    let operation = context.operation();
    context.set_status(OK);
    if operation == START_ASYNC {
        with_runtime_mut(|runtime| {
            let entry = runtime
                .tasks
                .space(service)
                .expect("missing ready service")
                .entry;
            runtime
                .tasks
                .set_runnable(service, task_context(entry, service));
            runtime.services[group] = ServiceState::RunningAsync;
        });
        writeln!(serial, "Service async: queued task={}", service + 1).unwrap();
        return;
    }
    with_runtime_mut(|runtime| runtime.services[group] = ServiceState::BlockingClient(*context));
    writeln!(serial, "Task {} suspend: CR3=0x{root:x}", index + 1).unwrap();
    launch(&mut serial, service)
}

fn resume_client(serial: &mut Serial, service: usize, clean: bool) -> ! {
    let client = peer(service);
    let (root, context) = with_runtime_mut(|runtime| {
        let context = match mem::replace(
            &mut runtime.services[service_group(service)],
            ServiceState::Finished,
        ) {
            ServiceState::BlockingClient(context) => context,
            ServiceState::RunningAsync => runtime
                .tasks
                .take_runnable(client)
                .expect("missing runnable client"),
            _ => panic!("missing active service"),
        };
        let root = runtime.tasks.space(client).expect("missing client").root();
        (root, context)
    });
    let outcome = if clean { "exited" } else { "faulted" };
    writeln!(
        serial,
        "Task {} resume: CR3=0x{root:x} service={outcome}",
        client + 1
    )
    .unwrap();
    resume_task(root, &context)
}

fn enter_bootstrap_root() -> u64 {
    let kernel_root = with_runtime(|runtime| runtime.programs.kernel_root);
    switch_tracked_root(kernel_root);
    // SAFETY: The BSP remains at ring zero with PCID disabled after the switch.
    let active = unsafe { x86::active_root() };
    assert_eq!(active, kernel_root);
    active
}

fn restart_service(serial: &mut Serial, client_root: u64, service: usize) -> u64 {
    enter_bootstrap_root();
    let (root, stack, reused) = with_runtime_mut(|runtime| {
        assert!(runtime.tasks.space(service).is_none());
        let expected = runtime.retired_services[service_group(service)]
            .take()
            .expect("missing retired service frames");
        let frames = expected.map(|address| {
            address.map(|address| {
                runtime
                    .programs
                    .allocator
                    .take_recycled(address)
                    .expect("missing recycled service frame")
            })
        });
        let task = runtime
            .programs
            .template
            .rebuild(
                &mut runtime.programs.window,
                &mut runtime.programs.allocator,
                frames,
                None,
            )
            .expect("rebuild service");
        let addresses = (
            task.root(),
            task.stack_frame(),
            runtime.programs.template.owned_frames(),
        );
        #[cfg(feature = "serial-console")]
        runtime.domains.place(
            &mut runtime.tasks,
            service,
            nova_abi::domains::SYSTEM,
            task.allocated_frames() as u64,
        );
        runtime.tasks.task_mut(service).space = Some(task);
        addresses
    });
    let generation = ipc::restart(service);
    writeln!(
        serial,
        "Service restart: generation={generation} root=0x{root:x} stack_frame=0x{stack:x} reused={reused}"
    )
    .unwrap();
    switch_tracked_root(client_root);
    generation
}

fn reclaim(serial: &mut Serial, index: usize) {
    let active = enter_bootstrap_root();
    let cpu = this_cpu();
    with_runtime_mut(|runtime| retire(runtime, serial, cpu, index, active));
}

/// Retire task `index` and return its frames, under the kernel lock.
fn retire(runtime: &mut Runtime, serial: &mut Serial, cpu: usize, index: usize, active: u64) {
    // Only the CPU running a task retires it; no other CPU runs it.
    if runtime.current(cpu) == Some(index) {
        runtime.release_current(cpu);
    }
    assert!(
        (0..MAX_CPUS).all(|cpu| runtime.current(cpu) != Some(index)),
        "retired a task another CPU runs"
    );
    // A lent task comes back from its AP before its root retires, and a
    // waiting one stops waiting.
    runtime.tasks.take_runnable(index);
    #[cfg(feature = "serial-console")]
    if let Some(entry) = runtime.tasks.cancel_wait(index) {
        mailboxes::forget_waiter(runtime, entry, index);
    }
    assert!(runtime.task(index).retire(), "task root still in use");
    let record = runtime.tasks.task_mut(index);
    let task = record.space.take().expect("task already retired");
    record.authority = authority::Authority::NONE;
    #[cfg(feature = "serial-console")]
    record.vfs.clear();
    if let Some(wait) = runtime.waiting_ipc.get_mut(index).and_then(Option::take) {
        writeln!(
            serial,
            "IPC cancel: task={} mailbox={}",
            index + 1,
            wait.mailbox
        )
        .unwrap();
    }
    let retired = task.root();
    assert_ne!(retired, active);
    // The release above charged the task's last cycles (ADR 0121).
    let cycles = task.cycles();
    crate::cputime::retire(cycles);
    let initial_frames = task.initial_frame_count();
    let unlisted = task.unlisted_frames();
    let programs = &mut runtime.programs;
    let addresses = task.reclaim_frames(&mut programs.allocator, &mut programs.window);
    let count = addresses.iter().flatten().count() + unlisted;
    // The task's domain was charged exactly the frames it returned.
    #[cfg(feature = "serial-console")]
    runtime
        .domains
        .retire(&mut runtime.tasks, index, count as u64, cycles);
    if runtime.program.uses_services() && !is_client(index) {
        let mut restart_frames = addresses;
        restart_frames[initial_frames..].fill(None);
        runtime.retired_services[service_group(index)] = Some(restart_frames);
    }
    let id = index + 1;
    writeln!(
        serial,
        "Task {id} reclaim: retired=0x{retired:x} active=0x{active:x} frames={count}"
    )
    .unwrap();
    if cfg!(feature = "smoke") {
        // The unlisted frames were scrubbed as they returned, before the
        // listed frames that verify_recycled takes back.
        verify_recycled(runtime, addresses);
        writeln!(serial, "Task {id} reuse: {count} zeroed frames").unwrap();
    }
    // Buffer frames return after the task's own frames, which keeps the
    // order verify_recycled expects.
    #[cfg(feature = "serial-console")]
    buffers::retire(runtime, serial, index);
    #[cfg(feature = "serial-console")]
    mailboxes::retire(runtime, serial, index);
    #[cfg(feature = "serial-console")]
    display::retire(runtime, serial, index);
    #[cfg(feature = "serial-console")]
    runtime
        .domains
        .release_table(&mut runtime.programs, &mut runtime.tasks, index);
}

fn verify_recycled(runtime: &mut Runtime, addresses: [Option<u64>; MAX_TASK_FRAMES]) {
    let frames = addresses.map(|address| address.map(|_| ()));
    let mut expected = addresses.into_iter().rev().flatten();
    let frames = frames.map(|slot| {
        slot.map(|()| {
            let frame = runtime
                .programs
                .allocator
                .allocate()
                .expect("missing recycled frame");
            assert_eq!(Some(frame.start()), expected.next());
            // SAFETY: The matching retired frame was initialized in the builder.
            // Inspect it without the first-map zeroing step to verify the scrub.
            let mut mapped = unsafe { WindowFrame::from_initialized(frame) };
            runtime
                .programs
                .window
                .with_frame(&mut mapped, |page| {
                    for word in 0..FRAME_WORDS {
                        assert_eq!(page.read_word(word).unwrap(), 0);
                    }
                })
                .expect("inspect recycled frame");
            mapped.into_physical()
        })
    });
    for frame in frames.into_iter().rev().flatten() {
        // SAFETY: This came from the same allocator and its temporary map is gone.
        unsafe { runtime.programs.allocator.release(frame) }.expect("recycled pool full");
    }
}

pub fn terminal_trap(
    serial: &mut Serial,
    vector: u64,
    error: u64,
    rip: u64,
    frame_rsp: u64,
    marker: u64,
    address: Option<u64>,
) -> ! {
    let (index, root) = current_task(frame_rsp);
    let id = index + 1;
    let program = with_runtime(|runtime| runtime.program);
    #[cfg(feature = "serial-console")]
    let managed_child = program.manages_children() && index != children::PARENT_SLOT;
    #[cfg(not(feature = "serial-console"))]
    let managed_child = false;
    // The shell and the desktop server report an exit status, not a marker.
    #[cfg(feature = "serial-console")]
    let shell = matches!(
        program,
        Program::Shell
            | Program::Desktop
            | Program::Domains
            | Program::Tenants
            | Program::Cpu
            | Program::Namespaces
            | Program::Disk
            | Program::Io
            | Program::Manager
    );
    #[cfg(not(feature = "serial-console"))]
    let shell = false;
    let expected_marker = if program == Program::Hello || managed_child {
        HELLO_EXIT_MARKER
    } else {
        // Paged slots hold only the domain supervisor's children, which
        // report a status instead of a marker.
        EXIT_MARKERS
            .get(index)
            .copied()
            .unwrap_or(HELLO_EXIT_MARKER)
    };
    let exited = vector == x86::USER_EXIT_VECTOR;
    let clean = exited && marker == if shell { 0 } else { expected_marker };
    if shell && exited {
        writeln!(
            serial,
            "Task {id} exit: CPL=3 CR3=0x{root:x} status={marker} rsp0=verified"
        )
        .unwrap();
    } else if clean {
        writeln!(
            serial,
            "Task {id} exit: CPL=3 CR3=0x{root:x} marker=0x{marker:x} rsp0=verified"
        )
        .unwrap();
    } else if let Some(address) = address {
        let _ = writeln!(
            serial,
            "User FAULT: CPL=3 vector={vector} error=0x{error:x} rip=0x{rip:x} cr2=0x{address:x} rsp0=verified"
        );
    } else {
        let _ = writeln!(
            serial,
            "User FAULT: task={id} vector={vector} rip=0x{rip:x}"
        );
    }

    let service = peer(index);
    let cancel_service = program.uses_services()
        && is_client(index)
        && with_runtime(|runtime| runtime.tasks.space(service).is_some());
    if cancel_service {
        ipc::revoke(service, serial);
    }
    if program.uses_services() {
        ipc::revoke(index, serial);
    }
    #[cfg(feature = "serial-console")]
    if managed_child {
        children::finish_channel(serial, index, clean);
        // A Terminal that ends cancels the program it runs.
        children::orphan(serial, index);
    }
    reclaim(serial, index);
    if program.uses_services() && !is_client(index) {
        resume_client(serial, index, clean);
    }
    if cancel_service {
        reclaim(serial, service);
    }
    #[cfg(feature = "serial-console")]
    if program.manages_children() {
        if managed_child {
            use nova_abi::user::{TASK_EXITED, TASK_FAILED, TASK_FAULTED};
            let outcome = if clean {
                TASK_EXITED
            } else if shell && exited {
                TASK_FAILED
            } else {
                TASK_FAULTED
            };
            let detail = if exited { marker } else { vector };
            children::complete(serial, index, children::Completion { outcome, detail });
        } else {
            children::cancel_all(serial);
        }
    }
    let clients_clean = with_runtime_mut(|runtime| {
        if !managed_child {
            runtime.clients_clean &= clean;
        }
        runtime.clients_clean
    });
    // With nothing queued, the BSP waits for lent tasks, or answers a waiter
    // that no task can answer any more.
    let next = next_for_bsp();
    assert!(next.is_some() || with_runtime(|runtime| runtime.tasks.live().next().is_none()));
    if let Some((_, root, next)) = next {
        resume_task(root, &next);
    }
    #[cfg(feature = "serial-console")]
    {
        // Final retirement cleared every task and IRQs remain masked.
        let mut runtime = RUNTIME
            .with(this_cpu(), |slot| slot.0.take())
            .expect("missing retired program");
        // The domains it left go, with their record pages, before the frame
        // count is checked.
        runtime.domains.finish(&mut runtime.programs);
        assert_eq!(
            runtime.programs.allocator.recycled_frames(),
            runtime.expected_returned_frames
        );
        assert!(
            !runtime.tasks.any_lent(),
            "a task outlived its program on loan"
        );
        if runtime.program.supervises_domains() {
            report_loans(serial);
        }
        // SAFETY: The BSP is in ring zero with IF clear, no task is live and
        // nothing else uses PIT channel 2.
        unsafe { crate::cputime::report(serial, Some(runtime.domains.time())) };
        diskio::report(serial);
        report_observer(serial);
        // SAFETY: The active root is the bootstrap root and no user task remains.
        unsafe { x86::mask_timer() };
        // The desktop session's init restarts its server and reports
        // when it gives up (docs/adr/kernel-desktop-session-init.md).
        let desktop_failed = (program, index, exited, marker)
            == (
                Program::Desktop,
                children::PARENT_SLOT,
                true,
                nova_abi::user::DESKTOP_EXIT_FAILED,
            );
        let outcome = crate::console::Outcome {
            clean: clients_clean,
            desktop_failed,
        };
        crate::console::resume(runtime.programs, program, outcome);
    }
    #[cfg(not(feature = "serial-console"))]
    finish_terminal(clean, address.is_some(), clients_clean)
}

/// Report the slices that APs ran of the program's lent tasks.
#[cfg(feature = "serial-console")]
fn report_loans(serial: &mut Serial) {
    let Some(loans) = crate::ap::loans::counts() else {
        return;
    };
    writeln!(
        serial,
        "AP loans: {} slices of ordinary tasks ran on {} APs; the APs served {} system calls, {} of them heap changes and {} object calls, {} slices ended at a served yield, {} at a served mailbox wait and {} at a served exit; {} system calls and {} faults restart on the BSP, {} of the calls given back for a recall; {} slices were preempted; the BSP recalled {} running and cancelled {} offered, and idled {} times beside lent tasks, woken {} times by APs and {} times by the PIT.",
        loans.slices,
        loans.cpus,
        loans.served,
        loans.heaps,
        loans.objects,
        loans.yielded,
        loans.waited,
        loans.exited,
        loans.calls,
        loans.faults,
        loans.deferred,
        loans.preempted,
        loans.recalled,
        loans.cancelled,
        loans.idled,
        loans.wakes,
        loans.idle_ticks
    )
    .unwrap();
    writeln!(
        serial,
        "Object pages: APs unmapped {} object pages, and the BSP flushed stale translations {} times before touching object pages.",
        loans.object_unmaps,
        BSP_OBJECT_FLUSHES.swap(0, core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    writeln!(
        serial,
        "Task placement: {} times an ordinary task was queued on an AP; APs took {} slices from their own queues and stole {}; the BSP handed {} running tasks to APs and took {} from APs' queues.",
        loans.placed, loans.own, loans.stolen, loans.handed, loans.bsp_stolen
    )
    .unwrap();
}

/// Stop the AP that checked the runtime during the program and report it.
#[cfg(feature = "serial-console")]
fn report_observer(serial: &mut Serial) {
    let counts = lock_counts();
    let Some(report) = crate::ap::observer::finish() else {
        return;
    };
    let Some(cpu) = report.cpu else {
        writeln!(serial, "Runtime lock: no AP observed the program.").unwrap();
        return;
    };
    if let Some(failure) = report.failure {
        writeln!(serial, "Runtime lock: AP {cpu} found {failure}.").unwrap();
        return;
    }
    writeln!(
        serial,
        "Runtime lock: AP {cpu} checked {} snapshots of up to {} live and {} runnable tasks; the kernel lock was taken {} times, {} after waiting.",
        report.snapshots, report.most_live, report.most_runnable, counts.acquisitions, counts.waits
    )
    .unwrap();
}

#[cfg(not(feature = "serial-console"))]
fn finish_terminal(clean: bool, page_fault: bool, clients_clean: bool) -> ! {
    if cfg!(feature = "smoke") {
        let code = match (clean, page_fault) {
            _ if cfg!(feature = "multi-service-probe") => {
                if clients_clean {
                    0x1b
                } else {
                    0x12
                }
            }
            (true, _) if cfg!(feature = "ipc-wait-probe") => 0x1a,
            (true, _) if cfg!(feature = "scheduler-probe") => 0x19,
            (true, _) if cfg!(feature = "service-restart-probe") => 0x17,
            (true, _) if cfg!(feature = "service-fault-probe") => 0x16,
            (true, _) => 0x14,
            (false, true) => 0x15,
            (false, false) => 0x12,
        };
        // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
        unsafe { nova_hal::test_exit(code) }
    }
    nova_hal::halt()
}

pub fn current_task(frame_rsp: u64) -> (usize, u64) {
    let bottom = kernel_stack_bottom() as u64;
    assert!((bottom..bottom + STACK_SIZE as u64).contains(&frame_rsp));
    // SAFETY: The ring-zero trap handler runs with PCID disabled.
    let root = unsafe { x86::active_root() };
    let cpu = this_cpu();
    let index = with_runtime(|runtime| {
        let index = runtime.current(cpu).expect("trap without current task");
        let task = runtime.task(index);
        assert_eq!(task.execution_cpu(), Some(cpu));
        assert_eq!(task.root(), root);
        assert!(task.resident_cpus().contains(cpu));
        index
    });
    (index, root)
}

/// Probe-image control. Only the I/O scenario leader owns the epochs.
#[cfg(feature = "benchmark")]
fn profile(index: usize, start: u64) -> Result<u64, u64> {
    use nova_abi::user::{TASK_BAD_ARGUMENT, TASK_DENIED};
    if index != 0 || !with_runtime(|r| r.program == Program::Io) {
        return Err(TASK_DENIED);
    }
    #[cfg(feature = "storage-progress")]
    if start >= 2 {
        use core::sync::atomic::Ordering::SeqCst;
        use nova_hal::progress::*;
        return match start {
            2 => {
                ARM.store(true, SeqCst);
                Ok(0)
            }
            3 => Ok(DURING_TIMEOUT.load(SeqCst)),
            4 => Ok(DURING_DELETE.load(SeqCst)),
            5 => Ok(DURING_SERVICE.load(SeqCst)),
            6 => Ok(diskio::waits()),
            _ => Err(TASK_BAD_ARGUMENT),
        };
    }
    match start {
        1 if crate::cputime::hz() != 0 && metrics::start() => Ok(0),
        0 => {
            // SAFETY: The BSP has configured the UART and the task gate
            // masks interrupts. Formatted writes serialize transmission.
            let mut serial = unsafe { Serial::use_initialized() };
            metrics::finish(&mut serial, crate::cputime::hz()).map_err(|_| TASK_BAD_ARGUMENT)?;
            Ok(0)
        }
        _ => Err(TASK_BAD_ARGUMENT),
    }
}
