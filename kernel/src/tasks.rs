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
#[cfg(feature = "benchmark")]
pub(crate) mod domain_metrics;
#[cfg(feature = "serial-console")]
mod domains;
#[cfg(feature = "serial-console")]
mod grants;
#[cfg(feature = "serial-console")]
pub(crate) mod mailboxes;
#[cfg(feature = "serial-console")]
mod objects;
mod slots;
#[cfg(feature = "serial-console")]
mod vfs;

pub const SERVICE_COUNT: usize = 2;
pub const TASK_COUNT: usize = 2 * SERVICE_COUNT;
const EXIT_MARKERS: [u64; TASK_COUNT] = [0x4e4f5641, 0x4e4f5642, 0x4e4f5643, 0x4e4f5644];
pub(crate) const BOOTSTRAP_CPU_SLOT: usize = 0;

/// BSP scheduler and trap paths only. APs pass their slot explicitly.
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
    /// Program identity is fixed until all loans have been recalled.
    fn allows_yield(self) -> bool {
        #[cfg(feature = "serial-console")]
        return matches!(
            self,
            Self::Init
                | Self::Buffers
                | Self::Desktop
                | Self::Domains
                | Self::Tenants
                | Self::Cpu
                | Self::Namespaces
                | Self::Disk
                | Self::Io
                | Self::Manager
        );
        #[cfg(not(feature = "serial-console"))]
        false
    }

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

#[cfg(any(feature = "benchmark", feature = "lock-profile"))]
use nova_hal::metrics;

mod bsp;
mod guard;
#[cfg(feature = "serial-console")]
mod rotation;

#[cfg(feature = "dispatch-check")]
pub(crate) mod attempts;

/// The shared task runtime, from program startup until the last task
/// retires. Every CPU that reads or changes it holds the kernel lock, with
/// interrupts masked, for one short access at a time. See ADR 0111.
static RUNTIME: KernelLock<RuntimeSlot> = {
    let lock = KernelLock::new(RuntimeSlot(None));
    #[cfg(feature = "dispatch-check")]
    let lock = lock.tracking(&attempts::ATTEMPTS);
    lock
};

/// The runtime slot behind the kernel lock.
struct RuntimeSlot(Option<Runtime>);

impl RuntimeSlot {
    /// Caller has refreshed its object translations under the shared
    /// guard, or exclusively owns the private BSP program.
    fn synchronized(&mut self) -> Option<&mut Runtime> {
        let runtime = self.0.as_mut()?;
        #[cfg(feature = "serial-console")]
        rotation::restore(runtime);
        Some(runtime)
    }
}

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
        self.release_current_at(cpu, crate::cputime::now());
    }

    fn release_current_at(&mut self, cpu: usize, boundary: u64) {
        if let Some(index) = self.current[cpu].take().map(usize::from) {
            assert_eq!(cpu, BOOTSTRAP_CPU_SLOT);
            BSP_TRAP.with(|entry| assert_ne!(entry.map(|identity| identity.0), Some(index)));
            let task = self.task(index);
            assert!(!task.resident_cpus().contains(cpu));
            assert!(task.release_at(cpu, boundary));
        }
    }
}

#[cfg(feature = "lock-profile")]
pub(crate) mod contention;
mod scheduling;

impl Runtime {
    /// Queue the BSP's current task `current`, which a tick or yield stops
    /// with `context`, on an AP when it is an ordinary task that an AP may
    /// take. Commit ordinary placement before waking an AP. Return
    /// `None` if the task stays on the BSP (ADR 0118).
    #[cfg(feature = "serial-console")]
    fn hand_off(&mut self, current: usize, context: x86::UserContext) -> Option<Next> {
        if !self.tasks.placed_on_ap(current) {
            return None;
        }
        if !crate::cputime::unreserved_path(self.task(current).cpu_domain()) {
            // Preserve a scheduling opportunity for a competing guarantee
            // between lending and BSP stealing (two-CPU demand probe).
            self.tasks.set_runnable(current, context);
            crate::ap::loans::note_handed();
            return Some(Next::Requeue(self.tasks.lend()));
        }
        // Stop executing before an idle AP can claim the published
        // continuation. The guard protects the frame until selection.
        assert_eq!(self.current(BOOTSTRAP_CPU_SLOT), Some(current));
        load_tracked_root(self, BOOTSTRAP_CPU_SLOT, None);
        self.release_current(BOOTSTRAP_CPU_SLOT);
        self.tasks.set_runnable(current, context);
        crate::ap::loans::note_handed();
        Some(self.take_or_idle())
    }
}

/// An advisory read of the published queue mask, without taking the runtime.
pub(crate) fn guaranteed_work() -> bool {
    slots::Tasks::guaranteed_work()
}

/// Advisory snapshot for local dispatch. A concurrent enqueue can
/// require preemption at the following one-shot timer interrupt.
pub(crate) fn queues_empty() -> bool {
    slots::Tasks::queue_is_empty()
}

/// Whether AP run queues hold tasks that an AP may take. An AP checks this
/// before it idles, without the kernel lock (ADR 0118).
pub(crate) fn placed_work() -> bool {
    slots::Tasks::placed_work()
}

/// Work placed on this AP or an eligible steal victim.
pub(crate) fn placed_for(cpu: usize) -> bool {
    placement_pressure(cpu) != nova_abi::smp::ApPlacement::Empty
}

pub(crate) fn placement_pressure(cpu: usize) -> nova_abi::smp::ApPlacement {
    slots::Tasks::placement_pressure(cpu)
}

/// Selection commits execution and root ownership before returning.
/// Only the saved frame and wake set leave the scheduler.
#[expect(
    clippy::large_enum_variant,
    reason = "The trap frame is returned inline without allocation"
)]
enum Next {
    Run(x86::UserContext, CpuMask),
    /// Wake these APs, offered tasks, and wait for a lent task to come
    /// back or to answer a waiter.
    #[cfg_attr(not(feature = "serial-console"), expect(dead_code))]
    Idle(CpuMask, Option<u64>),
    /// Release the scheduler and wake eligible peers before selecting again.
    Requeue(CpuMask),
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
fn next_for_bsp(mut decision: Next) -> Option<x86::UserContext> {
    loop {
        match decision {
            Next::Run(next, offered) => {
                crate::ap::loans::wake(offered);
                return Some(next);
            }
            Next::Done => return None,
            Next::Requeue(offered) => {
                crate::ap::loans::wake(offered);
                decision = with_runtime_mut(Runtime::take_or_idle);
            }
            Next::Idle(offered, quota_period) => {
                #[cfg(feature = "dispatch-check")]
                attempts::mark(BOOTSTRAP_CPU_SLOT);
                crate::ap::loans::wake(offered);
                // The scheduling decision already published the idle
                // mark before releasing the guard and waking any AP.
                let ticks = crate::ap::loans::quota_ticks();
                if slots::Tasks::bsp_queue_is_empty() {
                    let before = crate::ap::loans::idle_interrupts();
                    // SAFETY: The BSP is in ring zero with interrupts masked.
                    // Only IRQ0 and the AP wake are unmasked, and both gates
                    // return to ring zero.
                    unsafe { x86::wait_for_interrupt() };
                    // The final queue check can skip HLT altogether. Count
                    // only completed waits, including repeated ones.
                    if !crate::ap::loans::note_idle(before) {
                        // A virtual CPU may leave HLT before the guest
                        // observes delivery. Give pending IRQs a bounded
                        // window without another halt or runtime ticket.
                        // Include one interval of timer delivery slack.
                        // An AP publishes work before sending its wake.
                        // Allow a short delivery window after first seeing
                        // work, still bounded by the original idle deadline.
                        let start = crate::cputime::now();
                        let hz = crate::cputime::hz();
                        let limit = (hz / u64::from(x86::TIMER_HZ)) * 2;
                        let mut ready = None;
                        for poll in 0..65536 {
                            let elapsed = crate::cputime::now().wrapping_sub(start);
                            if ready.is_none() && !slots::Tasks::bsp_queue_is_empty() {
                                ready = Some(elapsed);
                            }
                            if poll >= 64
                                && (elapsed >= limit
                                    || ready.is_some_and(|seen| {
                                        elapsed.saturating_sub(seen) >= hz / 1000
                                    }))
                            {
                                break;
                            }
                            // SAFETY: Same idle stack and enabled gates
                            // as above. No scheduler lock is held.
                            unsafe { x86::poll_interrupts() };
                            if crate::ap::loans::idle_interrupts() != before {
                                crate::ap::loans::note_late_irq(ready.is_some() && poll >= 64);
                                break;
                            }
                        }
                    }
                }
                // No loan, runnable work or pending disk retry can change
                // eligibility before the same period expires. Never repeat
                // a wake offer or renew based on an unconfirmed HLT alone.
                if let Some(start) = quota_period
                    && ticks != crate::ap::loans::quota_ticks()
                    && !slots::deferred_writes()
                    && queues_empty()
                    && crate::cputime::period_start() == start
                    && crate::cputime::period_open(start)
                {
                    #[cfg(feature = "dispatch-check")]
                    attempts::verify(BOOTSTRAP_CPU_SLOT);
                    crate::ap::loans::note_quota_skip();
                    decision = Next::Idle(CpuMask::EMPTY, quota_period);
                    continue;
                }
                crate::ap::loans::set_bsp_idle(false, false);
                decision = with_runtime_mut(Runtime::take_or_idle);
            }
        }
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
    bsp::select(program);
    let mut tasks = slots::Tasks::new(program.allows_yield());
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
                .expect("cannot create task")
                .in_slot(slot),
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
    bsp::with_slot(|slot| {
        assert!(slot.0.is_none());
        #[cfg(feature = "serial-console")]
        mailboxes::reset();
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
    });
    crate::ap::observer::start();
    // SAFETY: The IRQ gates are installed and the BSP keeps IF clear in ring zero.
    // All returning user entries preserve the legacy FP state.
    unsafe {
        x86::enable_user_floating_point();
        // No task runs yet and PIT channel 2 has no other user.
        crate::cputime::calibrate(serial);
        x86::start_timer();
    }
    slots::reset_deferred_writes();
    #[cfg(feature = "lock-profile")]
    {
        MIGRATABLE_TICKS.store(0, core::sync::atomic::Ordering::Relaxed);
        LOCAL_TICKS.store(0, core::sync::atomic::Ordering::Relaxed);
        rotation::FIFO_RENEWED.store(0, core::sync::atomic::Ordering::Relaxed);
        rotation::RENEWED.store(0, core::sync::atomic::Ordering::Relaxed);
        rotation::EXTENDED.store(0, core::sync::atomic::Ordering::Relaxed);
        for count in rotation::DECISIONS
            .iter()
            .chain(&rotation::PATHS)
            .chain(&rotation::SHARED)
            .chain(&rotation::DESTINATIONS)
            .chain(&rotation::OFFERS)
            .chain(&rotation::LAST_RETURN)
            .chain(&rotation::MIXED_PAYERS)
            .chain(&rotation::REMOTE)
            .chain(&rotation::PEERS)
            .chain(&rotation::BACKLOG)
            .chain(&rotation::IPC_RETAINED)
        {
            count.store(0, core::sync::atomic::Ordering::Relaxed);
        }
        contention::reset();
        WINDOW_CALLS.store(0, core::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(all(feature = "dispatch-check", feature = "serial-console"))]
    for count in rotation::SWITCHES.iter().chain([&rotation::INSPECTIONS]) {
        count.store(0, core::sync::atomic::Ordering::Relaxed);
    }
    crate::cputime::begin_program();
    #[cfg(feature = "lock-profile")]
    if program == Program::Tenants {
        assert!(crate::cputime::hz() != 0 && metrics::start());
    }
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

/// BSP only. The private borrow and the shared guard both reject reentry.
#[cfg_attr(feature = "lock-profile", track_caller)]
fn with_runtime<T>(access: impl FnOnce(&Runtime) -> T) -> T {
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let wait = (!bsp::local()).then(|| metrics::Timer::new(metrics::WAIT));
    #[cfg(feature = "lock-profile")]
    let site = core::panic::Location::caller();
    bsp::with_slot(|slot| {
        #[cfg(feature = "lock-profile")]
        let _site = (!bsp::local()).then(|| contention::Hold::begin(site));
        #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
        drop(wait);
        #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
        let _hold = (!bsp::local()).then(|| metrics::Timer::new(metrics::HOLD));
        let _objects = ObjectView::enter();
        access(slot.synchronized().expect("missing task runtime"))
    })
}

/// Change the runtime under the same ownership rule.
#[cfg_attr(feature = "lock-profile", track_caller)]
fn with_runtime_mut<T>(access: impl FnOnce(&mut Runtime) -> T) -> T {
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let wait = (!bsp::local()).then(|| metrics::Timer::new(metrics::WAIT));
    #[cfg(feature = "lock-profile")]
    let site = core::panic::Location::caller();
    bsp::with_slot(|slot| {
        #[cfg(feature = "lock-profile")]
        let _site = (!bsp::local()).then(|| contention::Hold::begin(site));
        #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
        drop(wait);
        #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
        let _hold = (!bsp::local()).then(|| metrics::Timer::new(metrics::HOLD));
        let _objects = ObjectView::enter();
        access(slot.synchronized().expect("missing task runtime"))
    })
}

/// The object-page unmap count the BSP's translations reflect, and how
/// often the BSP flushed stale ones. Only the BSP uses them, under the
/// kernel lock (ADR 0119).
#[cfg(feature = "serial-console")]
static BSP_OBJECT_VIEW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "serial-console")]
static BSP_OBJECT_FLUSHES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Whether another CPU unmapped object pages since the BSP last recorded its
/// view. A caller that flushes without the kernel lock leaves the view as is.
#[cfg(feature = "serial-console")]
fn bsp_objects_stale() -> bool {
    crate::paging::object_unmaps() != BSP_OBJECT_VIEW.load(core::sync::atomic::Ordering::Relaxed)
}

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
            if bsp_objects_stale() {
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
    counts: &mut nova_abi::smp::LockCounts,
) -> Option<Result<RuntimeView, &'static str>> {
    #[cfg(feature = "benchmark")]
    let wait = metrics::Timer::new(metrics::WAIT);
    let (slot, waited) = RUNTIME.lock_with_wait(cpu);
    #[cfg(feature = "benchmark")]
    drop(wait);
    #[cfg(feature = "benchmark")]
    let _hold = metrics::Timer::new(metrics::HOLD);
    #[cfg(feature = "lock-profile")]
    let _site = contention::Hold::begin(core::panic::Location::caller());
    counts.acquisitions += 1;
    counts.waits += u64::from(waited);
    enter();
    slot.0.as_ref().map(Runtime::check)
}

/// A recall while entering a control call transfers the reservation
/// to its own kernel stack. Never publish it through a CPU-indexed cell.
#[cfg(feature = "serial-console")]
#[must_use]
pub(crate) struct RecallTicket(nova_abi::smp::KernelTicket<'static, RuntimeSlot>);

#[cfg(feature = "serial-console")]
fn call_guard(
    cpu: usize,
    pending: &mut Option<RecallTicket>,
    wanted: impl Fn() -> bool,
) -> Option<guard::Reporting> {
    if wanted() {
        return None;
    }
    #[cfg(feature = "lock-profile")]
    let _waiting = contention::Waiting::begin();
    let (ticket, _) = RUNTIME.reserve(cpu);
    while !ticket.ready() {
        // The current owner can be waiting for us to leave the user root.
        // Publish the return first, then reuse our place for settlement.
        if wanted() {
            assert!(pending.is_none());
            *pending = Some(RecallTicket(ticket));
            return None;
        }
        core::hint::spin_loop();
    }
    Some(guard::Reporting::new(ticket.enter(), cpu))
}

/// Queue the task that AP `cpu` returned after a lent slice, under the
/// kernel lock. `enter` runs first under the lock, as in `check_runtime`.
pub(crate) fn settle_loan(cpu: usize, again: bool, enter: impl FnOnce()) {
    collect(cpu, again, enter, || RUNTIME.dispatch_lock(cpu));
}

#[cfg(feature = "serial-console")]
impl RecallTicket {
    /// The AP has published its departure. The holder can now finish.
    pub(crate) fn settle(self, cpu: usize, enter: impl FnOnce()) {
        collect(cpu, true, enter, || self.0.enter());
    }
}

fn collect(
    cpu: usize,
    again: bool,
    enter: impl FnOnce(),
    acquire: impl FnOnce() -> nova_abi::smp::KernelGuard<'static, RuntimeSlot>,
) {
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let wait = metrics::Timer::new(metrics::WAIT);
    #[cfg(feature = "period-probe")]
    let requested = crate::cputime::now();
    let mut slot = acquire();
    #[cfg(feature = "period-probe")]
    let waited = crate::cputime::now().wrapping_sub(requested);
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    drop(wait);
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let _hold = metrics::Timer::new(metrics::HOLD);
    #[cfg(feature = "lock-profile")]
    let _site = contention::Hold::begin(core::panic::Location::caller());
    enter();
    // Only loan records and queued contexts participate in settlement.
    // Neither detached member can be lent or queued. The guard freezes
    // membership and period rollover, while BSP rotation may continue.
    // New arrivals publish through the queue masks checked on each turn.
    #[cfg(feature = "serial-console")]
    if rotation::active() && crate::cputime::period_open(crate::cputime::period_start()) {
        let runtime = slot.0.as_mut().expect("pair without runtime");
        #[cfg(feature = "period-probe")]
        runtime.domains.note_dispatch(waited);
        runtime.tasks.settle_loan(cpu, again, Some(runtime.program));
        #[cfg(feature = "dispatch-check")]
        rotation::SWITCHES[7].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        return;
    }
    // The runtime recalls every lent task before its program ends.
    if let Some(runtime) = slot.synchronized() {
        #[cfg(feature = "period-probe")]
        runtime.domains.note_dispatch(waited);
        runtime.roll_cpu_period();
        #[cfg(feature = "serial-console")]
        let supervisor = (runtime.current(BOOTSTRAP_CPU_SLOT) == Some(children::PARENT_SLOT))
            .then_some(runtime.program);
        #[cfg(not(feature = "serial-console"))]
        let supervisor = None;
        runtime.tasks.settle_loan(cpu, again, supervisor);
    }
}

/// Serve on AP `cpu` the system call in `context` of task `slot`, which is
/// lent to that AP, if the call needs nothing but the runtime: a mailbox
/// send, receive or wait, a heap change or an object operation. Queue for the runtime
/// and defer acquisition to settlement when `wanted` says that its holder is recalling the
/// task. Run `enter` once the lock is held. Return how the served call goes
/// on, or `None` to restart the call on the BSP (ADR 0113, ADR 0114).
#[cfg(feature = "serial-console")]
pub(crate) fn serve_lent_call(
    cpu: usize,
    pending: &mut Option<RecallTicket>,
    slot: usize,
    context: &mut x86::UserContext,
    wanted: impl Fn() -> bool,
    enter: impl FnOnce(),
) -> Option<Served> {
    use nova_abi::user::{
        TASK_DOMAIN_MEMORY, TASK_DOMAIN_QUERY, TASK_DOMAIN_QUOTAS, TASK_DOMAIN_RELEASE,
        TASK_HEAP_GROW, TASK_HEAP_SHRINK, TASK_MAILBOX_CREATE, TASK_MAILBOX_DESTROY,
        TASK_MAILBOX_GRANT, TASK_MAILBOX_RECEIVE, TASK_MAILBOX_SEND, TASK_MAILBOX_WAIT,
        TASK_MAILBOX_WAIT_QUEUE,
    };
    let operation = context.operation();
    if !matches!(
        operation,
        TASK_MAILBOX_SEND
            | TASK_MAILBOX_RECEIVE
            | TASK_MAILBOX_WAIT
            | TASK_MAILBOX_WAIT_QUEUE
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
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let wait = metrics::Timer::new(metrics::AP_WAIT);
    let mut guard = call_guard(cpu, pending, wanted)?;
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    drop(wait);
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let _hold = metrics::Timer::new(metrics::HOLD);
    #[cfg(feature = "lock-profile")]
    let _site = contention::Hold::begin(core::panic::Location::caller());
    enter();
    // Data transfers touch only the lent caller and registered waiters.
    // Neither can belong to the detached BSP queue. Keep object edits
    // and all other calls on the synchronized path.
    if matches!(
        operation,
        TASK_MAILBOX_SEND | TASK_MAILBOX_RECEIVE | TASK_MAILBOX_WAIT | TASK_MAILBOX_WAIT_QUEUE
    ) {
        let runtime = guard.0.as_mut()?;
        assert!(runtime.tasks.is_lent_to(slot, cpu));
        return Some(serve_lent_transfer(runtime, cpu, slot, context));
    }
    let runtime = guard.synchronized()?;
    // A lent task stays lent until the lock holder takes it back, and this
    // AP has not returned it.
    assert!(
        runtime.tasks.is_lent_to(slot, cpu),
        "an AP served a task it does not hold"
    );
    if matches!(operation, TASK_HEAP_GROW | TASK_HEAP_SHRINK) {
        serve_heap(runtime, context, cpu, slot);
        return Some(Served::Heap);
    }
    if domains::serve(runtime, context, slot) {
        return Some(Served::Object);
    }
    if matches!(
        operation,
        TASK_MAILBOX_CREATE | TASK_MAILBOX_DESTROY | TASK_MAILBOX_GRANT
    ) {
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
    unreachable!("unclassified lent operation")
}

#[cfg(feature = "serial-console")]
fn serve_lent_transfer(
    runtime: &mut Runtime,
    cpu: usize,
    slot: usize,
    context: &mut x86::UserContext,
) -> Served {
    if mailboxes::serve(runtime, context, slot) {
        // TABLE is released. Keep registration, root departure and park
        // in one lifecycle transaction. No deferred ticket exists here.
        let space = runtime.tasks.space(slot).expect("waiting task");
        crate::cpusets::note_end(cpu, space.cpu_domain());
        // SAFETY: Only the owning AP takes this branch on its kernel stack
        // with IF clear. The bootstrap root maps that stack and the records.
        unsafe { x86::switch_root(runtime.programs.kernel_root) };
        // SAFETY: Switching roots flushed the departing task on this CPU.
        assert!(unsafe { space.unpin_after_switch(cpu) } && space.release_execution(cpu));
        runtime.tasks.consume_loan(slot, cpu);
        runtime.tasks.park(slot, *context);
        // Recheck after registration and root departure. As in collect,
        // refill may inspect queued and lent tasks while the BSP rotates.
        // Rollover needs all address spaces back in the shared records.
        if rotation::active() && crate::cputime::period_open(crate::cputime::period_start()) {
            #[cfg(feature = "lock-profile")]
            rotation::IPC_RETAINED[1].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        } else {
            rotation::restore(runtime);
            runtime.roll_cpu_period();
        }
        runtime.tasks.settle_loan(cpu, true, None);
        Served::Wait
    } else {
        #[cfg(feature = "lock-profile")]
        if rotation::active() {
            rotation::IPC_RETAINED[0].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        Served::Resume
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
    pending: &mut Option<RecallTicket>,
    slot: usize,
    context: &x86::UserContext,
    wanted: impl Fn() -> bool,
    enter: impl FnOnce(),
) -> bool {
    use nova_abi::user::{TASK_EXITED, TASK_FAILED};
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let wait = metrics::Timer::new(metrics::AP_WAIT);
    let Some(mut guard) = call_guard(cpu, pending, wanted) else {
        return false;
    };
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    drop(wait);
    #[cfg(any(feature = "benchmark", feature = "lock-profile"))]
    let _hold = metrics::Timer::new(metrics::HOLD);
    #[cfg(feature = "lock-profile")]
    let _site = contention::Hold::begin(core::panic::Location::caller());
    enter();
    let Some(runtime) = guard.synchronized() else {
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
    let removed = crate::paging::object_unmaps() - unmaps;
    crate::ap::loans::note_object_unmaps(removed);
    if removed != 0 {
        // SAFETY: Retirement left this AP on the bootstrap root, IF clear.
        // Flush retired object translations before inspecting other slots.
        unsafe { x86::switch_root(runtime.programs.kernel_root) };
    }
    // The consumed loan is free and no deferred ticket exists on a
    // successful exit. Refill here instead of queuing a second ticket.
    runtime.roll_cpu_period();
    runtime.tasks.settle_loan(cpu, true, None);
    true
}

/// Retire task `slot`, which exited on the AP that holds the kernel lock,
/// on the bootstrap root (ADR 0120).
#[cfg(feature = "serial-console")]
fn retire_on_ap(runtime: &mut Runtime, serial: &mut Serial, slot: usize) {
    let kernel_root = runtime.programs.kernel_root;
    // No CPU slot of an AP holds a current task; `retire` checks that no
    // CPU runs it.
    retire(runtime, serial, BOOTSTRAP_CPU_SLOT, slot, kernel_root, None);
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
    /// Registration consumed the loan and parked the frame on this AP.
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
        #[cfg(feature = "serial-console")]
        let paired = rotation::inspect(self)?;
        #[cfg(not(feature = "serial-console"))]
        let paired = 0;
        for cpu in 0..MAX_CPUS {
            if paired != 0 && cpu == BOOTSTRAP_CPU_SLOT {
                continue;
            }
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
        // Detached slots contributed neither spaces nor queued contexts.
        Ok(RuntimeView {
            live: live + paired,
            runnable: runnable + paired.saturating_sub(1),
        })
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
    unsafe { Serial::use_initialized() }.transmit(|serial| emit_console_byte_to(serial, byte))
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
        let (slot, root, next) = runtime.take_next()?;
        runtime.tasks.set_runnable(index, *context);
        activate_selected(runtime, slot, root);
        Some(next)
    });
    // With no other task ready, the write runs again at once.
    if let Some(next) = next {
        *context = next;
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
    #[cfg(feature = "lock-profile")]
    if bytes.starts_with(b"Scale: ") {
        // SAFETY: As below.
        contention::phase(&mut unsafe { Serial::use_initialized() });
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

mod dispatch;

fn change_user_heap(index: usize, user_root: u64, operation: u64, pages: u64) -> Result<u64, u64> {
    with_bootstrap(user_root, |runtime| {
        resize_heap(runtime, index, operation, pages, None)
    })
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
    let snapshot = with_runtime(|runtime| {
        task_snapshot(
            runtime
                .tasks
                .space(index)
                .expect("missing task address space"),
        )
    });
    report_snapshot(serial, index, snapshot)
}

fn task_snapshot(task: &crate::paging::TaskAddressSpace) -> (u64, u64, u64, u64) {
    (
        task.root(),
        task.stack_frame(),
        task.data_frame(),
        task.entry,
    )
}

fn report_snapshot(
    serial: &mut Serial,
    index: usize,
    (root, frame, data, entry): (u64, u64, u64, u64),
) -> (u64, u64) {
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
    resume_task(index, root, &context)
}

fn resume_task(index: usize, root: u64, context: &x86::UserContext) -> ! {
    schedule_root(index, root);
    // SAFETY: The context belongs to this live task. The tracked switch
    // already loaded its root, with the kernel stack preserved and IF masked.
    unsafe { x86::resume_user(context) }
}

fn schedule_root(index: usize, root: u64) {
    with_runtime_mut(|runtime| activate_selected(runtime, index, root));
}

/// Complete a BSP selection before publishing the outgoing task to APs.
/// Both address spaces stay live under the caller's scheduling guard.
fn activate_selected(runtime: &mut Runtime, index: usize, root: u64) {
    let cpu = this_cpu();
    // The selected task is off the queues. Revalidate its identity
    // under the runtime lock before claiming execution or touching CR3.
    let incoming = runtime.task(index);
    assert_eq!(incoming.root(), root, "selected slot changed address space");
    if runtime.current(cpu) == Some(index) {
        load_tracked_root(runtime, cpu, Some((index, incoming)));
        return;
    }
    let boundary = crate::cputime::now();
    assert!(
        incoming.claim_at(cpu, boundary),
        "task execution already owned"
    );
    load_tracked_root(runtime, cpu, Some((index, incoming)));
    runtime.release_current_at(cpu, boundary);
    runtime.current[cpu] = Some(u16::try_from(index).expect("task slot out of range"));
}

fn switch_tracked_root(root: u64) {
    with_runtime(|runtime| restore_root(runtime, root));
}

fn restore_root(runtime: &Runtime, root: u64) {
    let cpu = this_cpu();
    let incoming = (root != runtime.programs.kernel_root).then(|| {
        let index = runtime.current(cpu).expect("no current task");
        let task = runtime.task(index);
        assert_eq!(task.root(), root);
        (index, task)
    });
    load_tracked_root(runtime, cpu, incoming);
}

/// One BSP transaction for an operation requiring the frame window.
/// The caller retains its execution claim. Both success and error
/// results pass through root restoration before releasing the guard.
#[cfg_attr(feature = "lock-profile", track_caller)]
fn with_bootstrap<T>(root: u64, operation: impl FnOnce(&mut Runtime) -> T) -> T {
    with_runtime_mut(|runtime| {
        load_tracked_root(runtime, this_cpu(), None);
        // SAFETY: This BSP gate runs at CPL0 with PCID disabled.
        assert_eq!(unsafe { x86::active_root() }, runtime.programs.kernel_root);
        let result = operation(runtime);
        restore_root(runtime, root);
        #[cfg(feature = "lock-profile")]
        WINDOW_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        result
    })
}

/// Switch CPU `cpu`, the caller, to `incoming`'s root or the kernel root,
/// keeping the pins of the outgoing and incoming tasks exact.
fn load_tracked_root(runtime: &Runtime, cpu: usize, incoming: Option<(usize, &TaskAddressSpace)>) {
    // SAFETY: The CPU runs these transitions in ring zero with IF masked.
    let previous = unsafe { x86::active_root() };
    let kernel_root = runtime.programs.kernel_root;
    assert_eq!(cpu, BOOTSTRAP_CPU_SLOT);
    let root = incoming.map_or(kernel_root, |(_, task)| task.root());
    let outgoing = (previous != kernel_root).then(|| {
        let task = runtime.task(runtime.current(cpu).expect("no current task"));
        assert_eq!(task.root(), previous);
        task
    });
    if let Some((_, task)) = incoming {
        assert_eq!(task.execution_cpu(), Some(cpu));
        if previous != root {
            assert!(task.pin_on(cpu), "task root cannot be entered");
        }
    }
    // SAFETY: Both known roots preserve the supervisor stack and PCID and
    // global pages are disabled. The outgoing pin stays set through MOV CR3.
    unsafe { x86::switch_root(root) };
    let identity = incoming.map(|(index, task)| {
        assert!(task.resident_cpus().contains(cpu));
        (index, root, runtime.program, runtime.authority(index))
    });
    BSP_TRAP.with(|entry| *entry = identity);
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
    let next_slot = peer(task);
    let Some(next) = with_runtime_mut(|runtime| {
        let (root, next) = runtime.take_runnable(next_slot)?;
        assert!(runtime.waiting_ipc[task].is_none() && !runtime.tasks.is_runnable(task));
        runtime.waiting_ipc[task] = Some(IpcWait {
            mailbox,
            context: *context,
        });
        activate_selected(runtime, next_slot, root);
        Some(next)
    }) else {
        return false;
    };
    writeln!(serial, "IPC wait: task={} mailbox={mailbox}", task + 1).unwrap();
    *context = next;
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
    #[cfg(feature = "dispatch-check")]
    attempts::mark(BOOTSTRAP_CPU_SLOT);
    assert!(context.is_user());
    let (current, root, _program, _) =
        current_task_program((context as *mut x86::UserContext).addr() as u64);
    // SAFETY: This ring-zero interrupt gate masks interrupts and handles IRQ0.
    unsafe { x86::acknowledge_timer() };

    #[cfg(feature = "lock-profile")]
    let mut dispatch = rotation::Dispatch::begin(true);
    crate::paging::note_preemption(current, true);
    #[cfg(feature = "serial-console")]
    if rotation::switch(current, context, true) {
        return;
    }
    // Desktop children are pinned at spawn. A migratable worker can
    // stay when there is no shared placement or idle AP refill to serve.
    let local = current < TASK_COUNT || !crate::cpusets::has_ap();
    #[cfg(feature = "serial-console")]
    let (local, migratable) = if rotation::active() {
        (false, false)
    } else if local || _program == Program::Desktop {
        (true, false)
    } else {
        let eligible = crate::cpusets::dedicated().is_empty()
            && queues_empty()
            && crate::paging::ordinary_bsp(current);
        (false, eligible)
    };
    #[cfg(not(feature = "serial-console"))]
    let migratable = false;
    if (local || migratable)
        && slots::Tasks::bsp_queue_is_empty()
        && !slots::deferred_writes()
        && (crate::ap::loans::idle_cpus().is_empty()
            || (!placed_work() && !crate::ap::loans::local_work()))
        && crate::paging::renew_bsp(current)
    {
        #[cfg(feature = "lock-profile")]
        {
            attempts::verify(BOOTSTRAP_CPU_SLOT);
            LOCAL_TICKS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            if migratable {
                MIGRATABLE_TICKS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            }
        }
        return;
    }

    let (next, offered, requeued) = with_runtime_mut(|runtime| {
        // The tick charges the running task first, so that the limits see
        // its time before the next task is chosen (ADR 0122).
        runtime.task(current).charge_running(BOOTSTRAP_CPU_SLOT);
        #[cfg(feature = "lock-profile")]
        let period = crate::cputime::period_start();
        runtime.roll_cpu_period();
        // An entitled task yields the BSP at a tick only to another
        // entitled task (ADR 0123), and an ordinary one only to a task
        // that it does not run before by weight (ADR 0124).
        let next = runtime.take_next_for(Some(current));
        // A task whose domain reached its CPU limit stops at the tick even
        // when nothing else waits (ADR 0122).
        let throttled = next.is_none() && runtime.task(current).over_cpu_limit();
        #[cfg(feature = "lock-profile")]
        let classify = |dispatch: &mut rotation::Dispatch, handed| {
            if let Some((slot, ..)) = &next {
                dispatch.selected(current, *slot);
            } else {
                dispatch.no_selection(current, handed, throttled);
            }
            if period != crate::cputime::period_start() {
                dispatch.rolled();
            }
        };
        if next.is_some() || throttled {
            let waiting = current < TASK_COUNT && runtime.waiting_ipc[current].is_some();
            assert!(!waiting);
            runtime.tasks.set_runnable(current, *context);
        }
        // Decide handoff under the same guard as selection. A new
        // placement can then participate in this tick's single lend.
        #[cfg(feature = "serial-console")]
        if next.is_none()
            && !throttled
            && let Some(decision) = runtime.hand_off(current, *context)
        {
            #[cfg(feature = "lock-profile")]
            classify(&mut dispatch, true);
            return (None, CpuMask::EMPTY, Some(decision));
        }
        #[cfg(feature = "lock-profile")]
        classify(&mut dispatch, false);
        if throttled {
            return (
                None,
                CpuMask::EMPTY,
                Some(Next::Requeue(runtime.tasks.lend())),
            );
        }
        if let Some((index, root, _)) = &next {
            activate_selected(runtime, *index, *root);
        }
        let offered = runtime.tasks.lend();
        #[cfg(feature = "serial-console")]
        if let Some((slot, ..)) = &next {
            rotation::admit(runtime, current, *slot);
        }
        (next, offered, None)
    });
    if let Some(decision) = requeued {
        *context = next_for_bsp(decision).expect("the requeued task is live");
        return;
    }
    crate::ap::loans::wake(offered);
    let Some((next_task, next_root, next)) = next else {
        return;
    };
    #[cfg(feature = "dispatch-check")]
    if bsp::local() {
        assert_ne!(current, next_task);
        attempts::verify(BOOTSTRAP_CPU_SLOT);
    }
    #[cfg(feature = "scheduler-probe")]
    assert!(bsp::local());
    if cfg!(feature = "scheduler-probe") {
        // SAFETY: The BSP owns the probe console with interrupts masked.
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
    *context = next;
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
    resume_task(client, root, &context)
}

fn enter_bootstrap_root() -> u64 {
    let kernel_root = with_runtime(|runtime| {
        load_tracked_root(runtime, this_cpu(), None);
        runtime.programs.kernel_root
    });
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
        runtime.tasks.task_mut(service).space = Some(task.in_slot(service));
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
    #[cfg(feature = "serial-console")]
    let mut reports = buffers::Retirement::new();
    with_runtime_mut(|runtime| {
        reclaim_locked(
            runtime,
            serial,
            index,
            #[cfg(feature = "serial-console")]
            &mut reports,
        );
    });
    #[cfg(feature = "serial-console")]
    reports.write(serial);
}

/// BSP only. The caller holds the scheduling guard from its decision
/// through recall and retirement. Leave the bootstrap root active.
fn reclaim_locked(
    runtime: &mut Runtime,
    serial: &mut Serial,
    index: usize,
    #[cfg(feature = "serial-console")] reports: &mut buffers::Retirement,
) {
    let cpu = this_cpu();
    load_tracked_root(runtime, cpu, None);
    retire(
        runtime,
        serial,
        cpu,
        index,
        runtime.programs.kernel_root,
        #[cfg(feature = "serial-console")]
        Some(reports),
    );
}

/// Retire task `index` and return its frames, under the kernel lock.
fn retire(
    runtime: &mut Runtime,
    serial: &mut Serial,
    cpu: usize,
    index: usize,
    active: u64,
    #[cfg(feature = "serial-console")] reports: Option<&mut buffers::Retirement>,
) {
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
    buffers::retire(runtime, serial, index, reports);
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
    let (clients_clean, decision) = with_runtime_mut(|runtime| {
        if !managed_child {
            runtime.clients_clean &= clean;
        }
        (runtime.clients_clean, runtime.take_or_idle())
    });
    // With nothing queued, the BSP waits for lent tasks, or answers a waiter
    // that no task can answer any more.
    let next = next_for_bsp(decision);
    assert!(next.is_some() || with_runtime(|runtime| runtime.tasks.live().next().is_none()));
    if let Some(next) = next {
        // SAFETY: Selection claimed and pinned this live frame under the
        // scheduling guard. No further root switch occurred and IF is clear.
        unsafe { x86::resume_user(&next) }
    }
    #[cfg(feature = "serial-console")]
    {
        // Final retirement cleared every task and IRQs remain masked.
        let mut runtime = bsp::with_slot(|slot| slot.0.take()).expect("missing retired program");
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
        #[cfg(feature = "period-probe")]
        if runtime.program == Program::Io {
            writeln!(
                serial,
                "Shared writes: {} deferred, {} requeued before rollover.",
                runtime.tasks.write_deferrals, runtime.tasks.early_retries
            )
            .unwrap();
        }
        report_observer(serial);
        #[cfg(feature = "lock-profile")]
        if program == Program::Tenants {
            metrics::finish(serial, crate::cputime::hz()).unwrap();
        }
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

// Written by the BSP timer, reset and sampled at program boundaries.
#[cfg(feature = "lock-profile")]
static MIGRATABLE_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "lock-profile")]
static LOCAL_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

// The BSP updates this diagnostic only in completed window transactions.
#[cfg(feature = "lock-profile")]
static WINDOW_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Report the slices that APs ran of the program's lent tasks.
#[cfg(feature = "serial-console")]
fn report_loans(serial: &mut Serial) {
    #[cfg(feature = "lock-profile")]
    contention::report(serial);
    #[cfg(feature = "lock-profile")]
    writeln!(serial, "BSP mailbox replies: {}", mailboxes::replies()).unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(
        serial,
        "AP empty queue admissions: {}",
        crate::ap::loans::first_local()
    )
    .unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(
        serial,
        "BSP window calls: {}",
        WINDOW_CALLS.load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(
        serial,
        "BSP migratable ticks: {}",
        MIGRATABLE_TICKS.load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(
        serial,
        "BSP local ticks: {}",
        LOCAL_TICKS.load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "dispatch-check")]
    writeln!(
        serial,
        "BSP mixed switches: {} {} {} {}",
        rotation::SWITCHES[0].load(core::sync::atomic::Ordering::Relaxed),
        rotation::SWITCHES[1].load(core::sync::atomic::Ordering::Relaxed),
        rotation::SWITCHES[2].load(core::sync::atomic::Ordering::Relaxed),
        rotation::SWITCHES[3].load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "dispatch-check")]
    writeln!(
        serial,
        "BSP turns: {} {} {}",
        rotation::SWITCHES[4].load(core::sync::atomic::Ordering::Relaxed),
        rotation::SWITCHES[5].load(core::sync::atomic::Ordering::Relaxed),
        rotation::SWITCHES[6].load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "dispatch-check")]
    writeln!(
        serial,
        "BSP concurrent settlements: {}",
        rotation::SWITCHES[7].load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "dispatch-check")]
    writeln!(
        serial,
        "BSP pair inspections: {}",
        rotation::INSPECTIONS.load(core::sync::atomic::Ordering::Relaxed)
    )
    .unwrap();
    #[cfg(feature = "lock-profile")]
    {
        writeln!(
            serial,
            "BSP restart windows: {}",
            rotation::EXTENDED.load(core::sync::atomic::Ordering::Relaxed)
        )
        .unwrap();
        writeln!(
            serial,
            "BSP service renewals: {}",
            rotation::RENEWED.load(core::sync::atomic::Ordering::Relaxed)
        )
        .unwrap();
        writeln!(
            serial,
            "BSP FIFO renewals: {}",
            rotation::FIFO_RENEWED.load(core::sync::atomic::Ordering::Relaxed)
        )
        .unwrap();
        write!(serial, "BSP queue:").unwrap();
        for count in &rotation::BACKLOG {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP worker peers:").unwrap();
        for count in &rotation::PEERS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP remote competition:").unwrap();
        for count in &rotation::REMOTE {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP mixed payers:").unwrap();
        for count in &rotation::MIXED_PAYERS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP last returns:").unwrap();
        for count in &rotation::LAST_RETURN {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP restart offers:").unwrap();
        for count in &rotation::OFFERS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP handoff destinations:").unwrap();
        for count in &rotation::DESTINATIONS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP shared outcomes:").unwrap();
        for count in &rotation::SHARED {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP paths:").unwrap();
        for count in &rotation::PATHS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
        write!(serial, "BSP decisions:").unwrap();
        for count in &rotation::DECISIONS {
            write!(
                serial,
                " {}",
                count.load(core::sync::atomic::Ordering::Relaxed)
            )
            .unwrap();
        }
        writeln!(serial).unwrap();
    }
    let Some(loans) = crate::ap::loans::counts() else {
        return;
    };
    writeln!(
        serial,
        "Idle without loans: {} {}",
        loans.quota_ticks, loans.quota_wakes
    )
    .unwrap();
    writeln!(
        serial,
        "AP mailbox transfers without runtime: {}",
        loans.transfers
    )
    .unwrap();
    let [waits, answers] = crate::ap::loans::local_ipc();
    writeln!(
        serial,
        "AP mailbox waits and answers without runtime: {waits} {answers}"
    )
    .unwrap();
    writeln!(serial, "BSP unconfirmed halts: {}", loans.unconfirmed).unwrap();
    writeln!(serial, "BSP interrupts after ready: {}", loans.ready_irqs).unwrap();
    writeln!(serial, "BSP late interrupts: {}", loans.late_irqs).unwrap();
    writeln!(serial, "BSP local quota ticks: {}", loans.quota_skips).unwrap();
    writeln!(serial, "AP policy recalls: {}", loans.policy_recalls).unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(serial, "AP weighted switches: {}", loans.weighted_local).unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(serial, "AP competing yields: {}", loans.relays).unwrap();
    #[cfg(feature = "lock-profile")]
    writeln!(
        serial,
        "AP remote placement switches: {} {}",
        loans.remote[0], loans.remote[1]
    )
    .unwrap();
    #[cfg(feature = "lock-profile")]
    {
        writeln!(
            serial,
            "AP timer placement: {} {} {} {} {} {}",
            loans.timer_path[0],
            loans.timer_path[1],
            loans.timer_path[2],
            loans.timer_path[3],
            loans.timer_path[4],
            loans.timer_path[5]
        )
        .unwrap();
        writeln!(
            serial,
            "BSP retained across AP IPC: {} {}",
            rotation::IPC_RETAINED[0].load(core::sync::atomic::Ordering::Relaxed),
            rotation::IPC_RETAINED[1].load(core::sync::atomic::Ordering::Relaxed)
        )
        .unwrap();
        for (name, [published, direct, from_loop, recovered]) in
            ["arrivals", "backlog"].into_iter().zip(loans.admissions)
        {
            assert_eq!(published, direct + from_loop + recovered);
            writeln!(
                serial,
                "AP {name}: {published} {direct} {from_loop} {recovered}"
            )
            .unwrap();
        }
        let [published, direct, from_loop, recovered] = loans.mailbox_wakes;
        assert_eq!(published, direct + from_loop + recovered);
        writeln!(
            serial,
            "AP mailbox wakes: {published} {direct} {from_loop} {recovered}"
        )
        .unwrap();
    }
    writeln!(serial, "AP task queue switches: {}", loans.local_queue).unwrap();
    writeln!(serial, "AP resident switches: {}", loans.reused).unwrap();
    writeln!(serial, "AP timer switches: {}", loans.timer_switches).unwrap();
    writeln!(serial, "AP direct switches: {}", loans.direct).unwrap();
    writeln!(serial, "AP yields within slice: {}", loans.local_yields).unwrap();
    if loans.local != 0 {
        writeln!(serial, "AP local continuations: {}", loans.local).unwrap();
    }
    if loans.renewed != 0 {
        writeln!(serial, "AP renewals: {}", loans.renewed).unwrap();
    }
    writeln!(
        serial,
        "AP loans: {} slices of ordinary tasks ran on {} APs; the APs served {} system calls, {} of them heap changes and {} object calls, {} slices ended at a served yield, {} at a served mailbox wait and {} at a served exit; {} system calls and {} faults restart on the BSP, {} of the calls given back for a recall; {} slices were preempted; the BSP recalled {} running and cancelled {} offered, and idled {} times beside lent tasks, woken {} times by APs and {} times by the PIT, with {} spurious PIC and {} spurious APIC interrupts.",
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
        loans.idle_ticks,
        loans.pic_spurious,
        loans.apic_spurious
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
        "AP local publications: {}",
        loans.local_publications
    )
    .unwrap();
    writeln!(serial, "AP local steals: {}", loans.local_stolen).unwrap();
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
    let Some(report) = crate::ap::observer::finish() else {
        #[cfg(feature = "lock-profile")]
        {
            let counts = lock_counts();
            writeln!(
                serial,
                "Unobserved tickets: {} waits in {}.",
                counts.waits, counts.acquisitions
            )
            .unwrap();
        }
        return;
    };
    // Read totals after the observer has published its last acquisition.
    let counts = lock_counts();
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
        "Runtime tickets: observer {} waits in {}, other {} waits in {}.",
        report.tickets.waits,
        report.tickets.acquisitions,
        counts.waits - report.tickets.waits,
        counts.acquisitions - report.tickets.acquisitions
    )
    .unwrap();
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
    let (index, root, ..) = current_task_program(frame_rsp);
    (index, root)
}

// Only the BSP publishes or reads this value with IRQs masked. Root
// transitions publish after the execution claim and pin, before releasing
// the old owner. No pointer into a reclaimable object page escapes.
type TrapIdentity = (usize, u64, Program, authority::Authority);
static BSP_TRAP: nova_abi::smp::SpinLock<Option<TrapIdentity>> = nova_abi::smp::SpinLock::new(None);

fn current_task_program(frame_rsp: u64) -> TrapIdentity {
    let bottom = kernel_stack_bottom() as u64;
    assert!((bottom..bottom + STACK_SIZE as u64).contains(&frame_rsp));
    // SAFETY: The ring-zero trap handler runs with PCID disabled.
    let root = unsafe { x86::active_root() };
    let identity = BSP_TRAP.with(|entry| entry.expect("trap without current task"));
    assert_eq!(identity.1, root);
    identity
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
        1 if crate::cputime::hz() != 0 && metrics::start() => {
            with_runtime(|_| domain_metrics::begin());
            Ok(0)
        }
        0 => {
            // SAFETY: The BSP has configured the UART and the task gate
            // masks interrupts. Formatted writes serialize transmission.
            let mut serial = unsafe { Serial::use_initialized() };
            with_runtime(|_| domain_metrics::end());
            metrics::finish(&mut serial, crate::cputime::hz()).map_err(|_| TASK_BAD_ARGUMENT)?;
            domain_metrics::report(&mut serial);
            Ok(0)
        }
        _ => Err(TASK_BAD_ARGUMENT),
    }
}
