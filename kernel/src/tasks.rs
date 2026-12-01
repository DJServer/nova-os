use core::fmt::Write;
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, ipc, kernel_stack_bottom,
    paging::{TASK_COUNT, TaskAddressSpace, USER_ENTRY, USER_STACK_TOP},
};

const EXIT_MARKERS: [u64; TASK_COUNT] = [0x4e4f5641, 0x4e4f5642];

// Only start() initializes this slot, once on the BSP with interrupts masked.
// The two roots and stack frames remain owned here throughout the demonstration.
static mut TASKS: Option<[TaskAddressSpace; TASK_COUNT]> = None;

/// # Safety
/// Call once on the BSP with the task roots built, TSS installed and interrupts masked.
pub unsafe fn start(serial: &mut Serial, spaces: [TaskAddressSpace; TASK_COUNT]) -> ! {
    assert_ne!(spaces[0].root(), spaces[1].root());
    assert_ne!(spaces[0].stack_frame(), spaces[1].stack_frame());
    // SAFETY: This is the only initialization and no task can run before it.
    unsafe { (&raw mut TASKS).write(Some(spaces)) };
    launch(serial, 0)
}

fn tasks() -> &'static [TaskAddressSpace; TASK_COUNT] {
    let slot = &raw const TASKS;
    // SAFETY: Only the BSP reads the slot. After initialization it is immutable.
    unsafe { (&*slot).as_ref() }.expect("missing task address spaces")
}

fn launch(serial: &mut Serial, index: usize) -> ! {
    let task = &tasks()[index];
    let id = index + 1;
    let root = task.root();
    let frame = task.stack_frame();
    writeln!(
        serial,
        "Task {id}: CR3=0x{root:x} frame=0x{frame:x} entry=0x{USER_ENTRY:x} stack=0x{USER_STACK_TOP:x}"
    )
    .unwrap();
    // SAFETY: The task root preserves the kernel, stack and TSS, with a private
    // user stack and the linked payload. Task IDs are the only user arguments.
    unsafe { x86::enter_user(root, USER_ENTRY, USER_STACK_TOP, id as u64) }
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
    if vector == x86::USER_EXIT_VECTOR && marker == EXIT_MARKERS[index] {
        writeln!(
            serial,
            "Task {id} exit: CPL=3 CR3=0x{root:x} marker=0x{marker:x} rsp0=verified"
        )
        .unwrap();
        if id < TASK_COUNT {
            launch(serial, id);
        }
        if cfg!(feature = "smoke") {
            nova_hal::test_exit(0x14);
        }
    } else if let Some(address) = address {
        let _ = writeln!(
            serial,
            "User FAULT: CPL=3 vector={vector} error=0x{error:x} rip=0x{rip:x} cr2=0x{address:x} rsp0=verified"
        );
        if cfg!(feature = "smoke") {
            nova_hal::test_exit(0x15);
        }
    } else {
        let _ = writeln!(
            serial,
            "User FAULT: task={id} vector={vector} rip=0x{rip:x}"
        );
        if cfg!(feature = "smoke") {
            nova_hal::test_exit(0x12);
        }
    }
    nova_hal::halt()
}

pub fn current_task(frame_rsp: u64) -> (usize, u64) {
    let bottom = kernel_stack_bottom() as u64;
    assert!((bottom..bottom + STACK_SIZE as u64).contains(&frame_rsp));
    // SAFETY: The ring-zero trap handler runs with PCID disabled.
    let root = unsafe { x86::active_root() };
    let index = tasks()
        .iter()
        .position(|task| task.root() == root)
        .expect("unexpected task CR3");
    (index, root)
}
