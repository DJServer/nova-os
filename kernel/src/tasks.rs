use core::{fmt::Write, mem};
use nova_abi::{
    FrameAllocator, PhysicalFrame, RECYCLED_FRAME_CAPACITY,
    ipc::{CLOSED, DENIED, OK, Reply},
    user::{DISPATCH, RESTART, STACK_TOP, START_ASYNC},
};
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, ipc, kernel_stack_bottom,
    paging::{
        FRAME_WORDS, FrameWindow, TASK_COUNT, TASK_OWNED_FRAMES, TaskAddressSpace, TaskTemplate,
        WindowFrame,
    },
};

const EXIT_MARKERS: [u64; TASK_COUNT] = [0x4e4f5641, 0x4e4f5642];

const _: () = assert!(RECYCLED_FRAME_CAPACITY >= TASK_COUNT * TASK_OWNED_FRAMES);
const _: () = assert!(TASK_COUNT == 2);

struct Runtime {
    kernel_root: u64,
    allocator: FrameAllocator<'static>,
    window: FrameWindow,
    template: TaskTemplate,
    tasks: [Option<TaskAddressSpace>; TASK_COUNT],
    runnable: [Option<x86::UserContext>; TASK_COUNT],
    waiting_ipc: [Option<IpcWait>; TASK_COUNT],
    service: ServiceState,
    retired_service: Option<[u64; TASK_OWNED_FRAMES]>,
}

// The BSP initializes this once and owns it through all masked trap paths.
static mut RUNTIME: Option<Runtime> = None;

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
    fn take_runnable(&mut self, index: usize) -> Option<(u64, x86::UserContext)> {
        let context = self.runnable[index].take()?;
        let task = self.tasks[index].as_ref().expect("missing runnable task");
        Some((task.root(), context))
    }
}

/// # Safety
/// Call once on the BSP with the bootstrap root active, TSS installed and interrupts masked.
pub unsafe fn start(
    serial: &mut Serial,
    kernel_root: u64,
    allocator: FrameAllocator<'static>,
    window: FrameWindow,
    template: TaskTemplate,
    spaces: [TaskAddressSpace; TASK_COUNT],
) -> ! {
    assert_ne!(spaces[0].root(), spaces[1].root());
    assert_ne!(spaces[0].stack_frame(), spaces[1].stack_frame());
    assert_ne!(spaces[0].data_frame(), spaces[1].data_frame());
    // SAFETY: This is the only initialization and no task can run before it.
    unsafe {
        (&raw mut RUNTIME).write(Some(Runtime {
            kernel_root,
            allocator,
            window,
            template,
            tasks: spaces.map(Some),
            runnable: [None; TASK_COUNT],
            waiting_ipc: [None, None],
            service: ServiceState::Ready,
            retired_service: None,
        }))
    };
    // SAFETY: The IRQ gates are installed and the BSP keeps IF clear in ring zero.
    // The freestanding kernel target uses integer instructions only.
    unsafe {
        x86::require_integer_context();
        x86::start_timer();
    }
    writeln!(serial, "Scheduler: PIT IRQ0 at {} Hz", x86::TIMER_HZ).unwrap();
    launch(serial, 0)
}

fn with_runtime<T>(access: impl FnOnce(&Runtime) -> T) -> T {
    let slot = &raw const RUNTIME;
    // SAFETY: The sole BSP serializes the short read with resource retirement.
    access(unsafe { (&*slot).as_ref() }.expect("missing task runtime"))
}

fn with_runtime_mut<T>(access: impl FnOnce(&mut Runtime) -> T) -> T {
    let slot = &raw mut RUNTIME;
    // SAFETY: The BSP runs these non-reentrant accesses with interrupts masked.
    access(unsafe { (&mut *slot).as_mut() }.expect("missing task runtime"))
}

fn task_context(entry: u64, index: usize) -> x86::UserContext {
    x86::UserContext::initial(entry, STACK_TOP, (index + 1) as u64, ipc::generation())
}

fn launch(serial: &mut Serial, index: usize) -> ! {
    let (root, frame, data, entry) = with_runtime(|runtime| {
        let task = runtime.tasks[index]
            .as_ref()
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
    // SAFETY: The task root preserves the kernel, stack and TSS, with a private
    // user stack and the validated ELF entry. Arguments identify the task and connection.
    unsafe { x86::resume_user(root, &task_context(entry, index)) }
}

fn switch_user_frame(context: &mut x86::UserContext, root: u64, next: x86::UserContext) {
    *context = next;
    // SAFETY: The caller selects a live task and its captured frame, with IF
    // masked. Its root maps the supervisor RSP0 stack in use by this gate.
    unsafe { x86::switch_root(root) };
}

pub fn block_for_ipc(
    task: usize,
    mailbox: usize,
    context: &mut x86::UserContext,
    serial: &mut Serial,
) -> bool {
    let Some((root, next)) = with_runtime_mut(|runtime| {
        let peer = runtime.take_runnable(1 - task)?;
        assert!(runtime.waiting_ipc[task].is_none() && runtime.runnable[task].is_none());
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
        assert!(runtime.tasks[task].is_some() && runtime.runnable[task].is_none());
        // The callback consumes the ready word or observes closure from this mailbox.
        let reply = receive();
        assert!(matches!(reply.status, OK | CLOSED));
        waiter.context.set_ipc_reply(reply);
        runtime.runnable[task] = Some(waiter.context);
        Some(reply)
    })
}

#[unsafe(no_mangle)]
extern "C" fn nova_timer_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (current, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    // SAFETY: This ring-zero interrupt gate masks interrupts and handles IRQ0.
    unsafe { x86::acknowledge_timer() };

    let peer = 1 - current;
    let Some((next_root, next)) = with_runtime_mut(|runtime| {
        let next = runtime.take_runnable(peer)?;
        assert!(runtime.waiting_ipc[current].is_none() && runtime.runnable[current].is_none());
        runtime.runnable[current] = Some(*context);
        Some(next)
    }) else {
        return;
    };
    if cfg!(feature = "scheduler-probe") {
        // SAFETY: The timer gate is executing on the sole CPU with interrupts masked.
        let mut serial = unsafe { Serial::init() };
        writeln!(
            serial,
            "Timer switch: from={} to={} root=0x{root:x} next=0x{next_root:x} rip=0x{:x}",
            current + 1,
            peer + 1,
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
    let (ready, finished) = with_runtime(|runtime| {
        (
            matches!(runtime.service, ServiceState::Ready),
            matches!(runtime.service, ServiceState::Finished),
        )
    });
    // SAFETY: The caller came through an interrupt gate on the sole active CPU.
    let mut serial = unsafe { Serial::init() };
    if index == 0 && context.operation() == RESTART && finished && ipc::generation() == 1 {
        let generation = restart_service(&mut serial, root);
        with_runtime_mut(|runtime| runtime.service = ServiceState::Ready);
        context.set_status(OK);
        context.set_value(generation);
        return;
    }
    if index != 0 || !ready || !matches!(context.operation(), DISPATCH | START_ASYNC) {
        context.set_status(DENIED);
        writeln!(serial, "Service dispatch: denied task={}", index + 1).unwrap();
        return;
    }

    let operation = context.operation();
    context.set_status(OK);
    if operation == START_ASYNC {
        with_runtime_mut(|runtime| {
            let task = runtime.tasks[1].as_ref().expect("missing ready service");
            assert!(runtime.runnable[1].is_none());
            runtime.runnable[1] = Some(task_context(task.entry, 1));
            runtime.service = ServiceState::RunningAsync;
        });
        writeln!(serial, "Service async: queued task=2").unwrap();
        return;
    }
    with_runtime_mut(|runtime| runtime.service = ServiceState::BlockingClient(*context));
    writeln!(serial, "Task 1 suspend: CR3=0x{root:x}").unwrap();
    launch(&mut serial, 1)
}

fn resume_client(serial: &mut Serial, clean: bool) -> ! {
    let (root, context) = with_runtime_mut(|runtime| {
        let context = match mem::replace(&mut runtime.service, ServiceState::Finished) {
            ServiceState::BlockingClient(context) => context,
            ServiceState::RunningAsync => {
                runtime.runnable[0].take().expect("missing runnable client")
            }
            _ => panic!("missing active service"),
        };
        let root = runtime.tasks[0].as_ref().expect("missing client").root();
        (root, context)
    });
    let outcome = if clean { "exited" } else { "faulted" };
    writeln!(serial, "Task 1 resume: CR3=0x{root:x} service={outcome}").unwrap();
    // SAFETY: This frame was captured from the client under this root. Both
    // roots map the live kernel stack that supplies the saved context.
    unsafe { x86::resume_user(root, &context) }
}

fn enter_bootstrap_root() -> u64 {
    let kernel_root = with_runtime(|runtime| runtime.kernel_root);
    // SAFETY: The bootstrap root preserves all live supervisor mappings and
    // PGE/PCID are disabled. Loading it invalidates the retired translations.
    unsafe { x86::switch_root(kernel_root) };
    // SAFETY: The BSP remains at ring zero with PCID disabled after the switch.
    let active = unsafe { x86::active_root() };
    assert_eq!(active, kernel_root);
    active
}

fn restart_service(serial: &mut Serial, client_root: u64) -> u64 {
    enter_bootstrap_root();
    let (root, stack) = {
        let slot = &raw mut RUNTIME;
        // SAFETY: Only the BSP mutates the runtime, with interrupts masked.
        let runtime = unsafe { (&mut *slot).as_mut() }.expect("missing task runtime");
        assert!(runtime.tasks[1].is_none());
        let expected = runtime
            .retired_service
            .take()
            .expect("missing retired service frames");
        let mut frames: [PhysicalFrame; TASK_OWNED_FRAMES] = core::array::from_fn(|index| {
            let frame = runtime
                .allocator
                .allocate_recycled()
                .expect("missing recycled service frame");
            assert_eq!(frame.start(), expected[TASK_OWNED_FRAMES - 1 - index]);
            frame
        });
        frames.reverse();
        let task = runtime
            .template
            .rebuild(&mut runtime.window, frames)
            .expect("rebuild service");
        let addresses = (task.root(), task.stack_frame());
        runtime.tasks[1] = Some(task);
        addresses
    };
    let generation = ipc::restart();
    writeln!(
        serial,
        "Service restart: generation={generation} root=0x{root:x} stack_frame=0x{stack:x} reused={TASK_OWNED_FRAMES}"
    )
    .unwrap();
    // SAFETY: The client is live and maps the kernel stack containing this trap frame.
    unsafe { x86::switch_root(client_root) };
    generation
}

fn reclaim(serial: &mut Serial, index: usize) {
    let active = enter_bootstrap_root();
    let slot = &raw mut RUNTIME;
    // SAFETY: This is the only mutable borrow in this serialized retire path.
    let runtime = unsafe { (&mut *slot).as_mut() }.expect("missing task runtime");
    let task = runtime.tasks[index].take().expect("task already retired");
    runtime.runnable[index] = None;
    if let Some(wait) = runtime.waiting_ipc[index].take() {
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
    let frames = task.into_frames();
    let addresses = frames.each_ref().map(|frame| frame.start());
    if index == 1 {
        runtime.retired_service = Some(addresses);
    }
    let scrubbed = frames.map(|frame| {
        let mut mapped = WindowFrame::new(frame);
        runtime
            .window
            .with_frame(&mut mapped, |_| ())
            .expect("scrub retired frame");
        mapped.into_physical()
    });
    for frame in scrubbed {
        // SAFETY: The active root has changed, the owner is removed, and the
        // frame belongs only to the retired task. The scratch guard unmapped it.
        unsafe { runtime.allocator.release(frame) }.expect("retired frame pool full");
    }
    let id = index + 1;
    writeln!(
        serial,
        "Task {id} reclaim: retired=0x{retired:x} active=0x{active:x} frames={TASK_OWNED_FRAMES}"
    )
    .unwrap();
    if cfg!(feature = "smoke") {
        verify_recycled(runtime, addresses);
        writeln!(serial, "Task {id} reuse: {TASK_OWNED_FRAMES} zeroed frames").unwrap();
    }
}

fn verify_recycled(runtime: &mut Runtime, addresses: [u64; TASK_OWNED_FRAMES]) {
    let frames: [PhysicalFrame; TASK_OWNED_FRAMES] = core::array::from_fn(|index| {
        let frame = runtime
            .allocator
            .allocate()
            .expect("missing recycled frame");
        assert_eq!(frame.start(), addresses[TASK_OWNED_FRAMES - 1 - index]);
        // SAFETY: The matching retired frame was initialized in the builder.
        // Inspect it without the first-map zeroing step to verify the scrub.
        let mut mapped = unsafe { WindowFrame::from_initialized(frame) };
        runtime
            .window
            .with_frame(&mut mapped, |page| {
                for word in 0..FRAME_WORDS {
                    assert_eq!(page.read_word(word).unwrap(), 0);
                }
            })
            .expect("inspect recycled frame");
        mapped.into_physical()
    });
    for frame in frames.into_iter().rev() {
        // SAFETY: This came from the same allocator and its temporary map is gone.
        unsafe { runtime.allocator.release(frame) }.expect("recycled pool full");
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
    let clean = vector == x86::USER_EXIT_VECTOR && marker == EXIT_MARKERS[index];
    if clean {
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

    let cancel_service = index == 0 && with_runtime(|runtime| runtime.tasks[1].is_some());
    if cancel_service {
        ipc::revoke(1, serial);
    }
    ipc::revoke(index, serial);
    reclaim(serial, index);
    if index == 1 {
        resume_client(serial, clean);
    }
    if cancel_service {
        reclaim(serial, 1);
    }
    if cfg!(feature = "smoke") {
        let code = match (clean, address.is_some()) {
            (true, _) if cfg!(feature = "ipc-wait-probe") => 0x1a,
            (true, _) if cfg!(feature = "scheduler-probe") => 0x19,
            (true, _) if cfg!(feature = "service-restart-probe") => 0x17,
            (true, _) if cfg!(feature = "service-fault-probe") => 0x16,
            (true, _) => 0x14,
            (false, true) => 0x15,
            (false, false) => 0x12,
        };
        nova_hal::test_exit(code);
    }
    nova_hal::halt()
}

pub fn current_task(frame_rsp: u64) -> (usize, u64) {
    let bottom = kernel_stack_bottom() as u64;
    assert!((bottom..bottom + STACK_SIZE as u64).contains(&frame_rsp));
    // SAFETY: The ring-zero trap handler runs with PCID disabled.
    let root = unsafe { x86::active_root() };
    let index = with_runtime(|runtime| {
        runtime
            .tasks
            .iter()
            .position(|task| task.as_ref().is_some_and(|task| task.root() == root))
    })
    .expect("unexpected task CR3");
    (index, root)
}
