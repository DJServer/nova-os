use core::{fmt::Write, mem};
use nova_abi::ipc::{DENIED, OK};
use nova_abi::{FrameAllocator, PhysicalFrame, RECYCLED_FRAME_CAPACITY};
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, ipc, kernel_stack_bottom,
    paging::{
        FRAME_WORDS, FrameWindow, TASK_COUNT, TASK_OWNED_FRAMES, TaskAddressSpace, USER_ENTRY,
        USER_STACK_TOP, WindowFrame,
    },
};

const EXIT_MARKERS: [u64; TASK_COUNT] = [0x4e4f5641, 0x4e4f5642];

const _: () = assert!(RECYCLED_FRAME_CAPACITY >= TASK_COUNT * TASK_OWNED_FRAMES);

struct Runtime {
    kernel_root: u64,
    allocator: FrameAllocator<'static>,
    window: FrameWindow,
    tasks: [Option<TaskAddressSpace>; TASK_COUNT],
}

// The BSP initializes this once and owns it through all masked trap paths.
static mut RUNTIME: Option<Runtime> = None;

enum ServiceState {
    Ready,
    Running(x86::UserContext),
    Finished,
}

// The BSP serializes dispatch and completion with interrupts masked.
static mut SERVICE: ServiceState = ServiceState::Ready;

/// # Safety
/// Call once on the BSP with the bootstrap root active, TSS installed and interrupts masked.
pub unsafe fn start(
    serial: &mut Serial,
    kernel_root: u64,
    allocator: FrameAllocator<'static>,
    window: FrameWindow,
    spaces: [TaskAddressSpace; TASK_COUNT],
) -> ! {
    assert_ne!(spaces[0].root(), spaces[1].root());
    assert_ne!(spaces[0].stack_frame(), spaces[1].stack_frame());
    // SAFETY: This is the only initialization and no task can run before it.
    unsafe {
        (&raw mut RUNTIME).write(Some(Runtime {
            kernel_root,
            allocator,
            window,
            tasks: spaces.map(Some),
        }))
    };
    launch(serial, 0)
}

fn with_runtime<T>(access: impl FnOnce(&Runtime) -> T) -> T {
    let slot = &raw const RUNTIME;
    // SAFETY: The sole BSP serializes the short read with resource retirement.
    access(unsafe { (&*slot).as_ref() }.expect("missing task runtime"))
}

fn launch(serial: &mut Serial, index: usize) -> ! {
    let (root, frame) = with_runtime(|runtime| {
        let task = runtime.tasks[index]
            .as_ref()
            .expect("missing task address space");
        (task.root(), task.stack_frame())
    });
    let id = index + 1;
    writeln!(
        serial,
        "Task {id}: CR3=0x{root:x} frame=0x{frame:x} entry=0x{USER_ENTRY:x} stack=0x{USER_STACK_TOP:x}"
    )
    .unwrap();
    // SAFETY: The task root preserves the kernel, stack and TSS, with a private
    // user stack and the linked payload. Task IDs are the only user arguments.
    unsafe { x86::enter_user(root, USER_ENTRY, USER_STACK_TOP, id as u64) }
}

#[unsafe(no_mangle)]
extern "C" fn nova_run_service_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (index, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    let state = &raw mut SERVICE;
    // SAFETY: The interrupt gate serializes service state on the sole active CPU.
    let ready = matches!(unsafe { &*state }, ServiceState::Ready);
    // SAFETY: The caller came through an interrupt gate on the sole active CPU.
    let mut serial = unsafe { Serial::init() };
    if index != 0 || !ready {
        context.set_status(DENIED);
        writeln!(serial, "Service dispatch: denied task={}", index + 1).unwrap();
        return;
    }

    context.set_status(OK);
    // SAFETY: Only this dispatch can leave Ready. The trap frame is on the kernel stack.
    unsafe { state.write(ServiceState::Running(*context)) };
    writeln!(serial, "Task 1 suspend: CR3=0x{root:x}").unwrap();
    launch(&mut serial, 1)
}

fn resume_client(serial: &mut Serial, clean: bool) -> ! {
    let state = &raw mut SERVICE;
    // SAFETY: Only the terminal handler of the active service can finish the dispatch.
    let ServiceState::Running(context) =
        (unsafe { mem::replace(&mut *state, ServiceState::Finished) })
    else {
        panic!("missing suspended client");
    };
    let root = with_runtime(|runtime| runtime.tasks[0].as_ref().expect("missing client").root());
    let outcome = if clean { "exited" } else { "faulted" };
    writeln!(serial, "Task 1 resume: CR3=0x{root:x} service={outcome}").unwrap();
    // SAFETY: This frame was captured from the client under this root. Both
    // roots map the live kernel stack that supplies the saved context.
    unsafe { x86::resume_user(root, &context) }
}

fn reclaim(serial: &mut Serial, index: usize) {
    let kernel_root = with_runtime(|runtime| runtime.kernel_root);
    // SAFETY: The bootstrap root preserves all live supervisor mappings and
    // PGE/PCID are disabled. Loading it invalidates the retired translations.
    unsafe { x86::switch_root(kernel_root) };
    // SAFETY: The BSP remains at ring zero with PCID disabled after the switch.
    let active = unsafe { x86::active_root() };
    assert_eq!(active, kernel_root);

    let slot = &raw mut RUNTIME;
    // SAFETY: This is the only mutable borrow in this serialized retire path.
    let runtime = unsafe { (&mut *slot).as_mut() }.expect("missing task runtime");
    let task = runtime.tasks[index].take().expect("task already retired");
    let retired = task.root();
    assert_ne!(retired, active);
    let frames = task.into_frames();
    let addresses = frames.each_ref().map(|frame| frame.start());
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
    ipc::close(index);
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

    reclaim(serial, index);
    if index == 1 {
        resume_client(serial, clean);
    }
    if with_runtime(|runtime| runtime.tasks[1].is_some()) {
        ipc::close(1);
        reclaim(serial, 1);
    }
    if cfg!(feature = "smoke") {
        let code = match (clean, address.is_some()) {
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
