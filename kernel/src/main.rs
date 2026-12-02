#![no_std]
#![no_main]

#[cfg(feature = "serial-console")]
mod console;
mod ipc;
mod paging;
mod tasks;

use core::{fmt::Write, mem::MaybeUninit, panic::PanicInfo};
use nova_abi::{
    FRAME_SIZE, FrameAllocator, Region,
    elf::{MAX_FILE_SIZE, UserElf},
};
use nova_boot::MAX_MEMORY_ENTRIES;
use nova_hal::{Serial, x86};
use paging::{
    FRAME_WINDOW_ADDRESS, FRAME_WORDS, FrameWindow, KernelPageTables, WindowFrame,
    double_fault_stack,
};

const STACK_SIZE: usize = 64 * 1024;
const FRAME_PROBE: bool = cfg!(all(
    feature = "smoke",
    not(any(
        feature = "panic-probe",
        feature = "fault-write-probe",
        feature = "fault-unmapped-probe",
        feature = "fault-execute-probe",
        feature = "fault-window-unmapped-probe",
        feature = "fault-window-execute-probe",
        feature = "fault-double-probe",
        feature = "user-probe",
        feature = "service-fault-probe",
        feature = "service-restart-probe",
        feature = "serial-console"
    ))
));

#[repr(align(16))]
struct KernelStack {
    _bytes: [u8; STACK_SIZE],
}

static mut KERNEL_STACK: KernelStack = KernelStack {
    _bytes: [0; STACK_SIZE],
};

fn kernel_stack_bottom() -> usize {
    (&raw mut KERNEL_STACK).addr()
}

#[unsafe(link_section = ".data.nova_nx_probe")]
static NX_PROBE: u8 = 0xc3; // RET, used only if the instruction fetch unexpectedly succeeds.

static mut BOOT_REGIONS: [Region; MAX_MEMORY_ENTRIES] = [Region {
    base: 0,
    length: 0,
    kind: 0,
}; MAX_MEMORY_ENTRIES];

// The BSP writes this before switching roots. The private root maps its BSS.
static mut USER_MODULE: [u8; MAX_FILE_SIZE] = [0; MAX_FILE_SIZE];

struct PrivateState {
    allocator: FrameAllocator<'static>,
    regions: &'static [Region],
    tables: KernelPageTables,
    module: &'static [u8],
}

// _start initializes this on the BSP. private_entry moves it out after the switch.
static mut SWITCH_STATE: MaybeUninit<PrivateState> = MaybeUninit::uninit();

/// # Safety
/// Limine enters once on the bootstrap CPU with a valid handoff and masked interrupts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start() -> ! {
    // SAFETY: Limine starts the BSP with interrupts masked. No other CPU uses COM1.
    let mut serial = unsafe { Serial::init() };
    writeln!(serial, "NovaOS {} x86_64", env!("CARGO_PKG_VERSION")).unwrap();
    // SAFETY: The linker reserves an aligned emergency stack in the mapped image.
    // Only this CPU is active at ring zero, with interrupts masked.
    unsafe {
        x86::install_exception_tables(
            double_fault_stack().end,
            (kernel_stack_bottom() + STACK_SIZE) as u64,
        )
    };
    // SAFETY: Limine entered in long mode at ring zero.
    unsafe { x86::check_paging_mode() }.expect("unsupported paging state");
    let storage = &raw mut BOOT_REGIONS;
    // SAFETY: Only this entry uses the buffer, on the sole active CPU before interrupts.
    // Limine owns the handoff and loader memory remains reserved while it is copied.
    let boot = unsafe { nova_boot::boot_info(&mut *storage) }.expect("invalid boot information");
    let module_storage = &raw mut USER_MODULE;
    // SAFETY: This is the BSP's only write to disjoint kernel-owned storage.
    // The trusted Limine module bytes still have their loader mapping here.
    let module =
        unsafe { nova_boot::copy_user_module(&mut *module_storage) }.expect("invalid boot module");
    let mut allocator = FrameAllocator::new(boot.regions, boot.kernel.clone())
        .expect("invalid physical memory map");
    let map = allocator.summary();
    writeln!(
        serial,
        "Memory map: {} entries, {} usable bytes",
        map.entries, map.usable_bytes
    )
    .unwrap();
    let frames = map.usable_bytes / FRAME_SIZE;
    writeln!(serial, "Frame allocator: {frames} frames available").unwrap();

    // SAFETY: The Limine direct map is active and the bootstrap allocator owns the usable frames.
    let tables =
        unsafe { KernelPageTables::build(&mut allocator, &boot.kernel, boot.direct_map_offset) }
            .expect("cannot build private page tables");
    // SAFETY: The BSP is at ring zero and check_paging_mode confirmed PCID is disabled.
    let old_root = unsafe { x86::active_root() };
    let root = tables.root();
    assert_ne!(old_root, root);
    writeln!(
        serial,
        "Paging: loader CR3 0x{old_root:x}, {} table frames",
        tables.used_frames
    )
    .unwrap();
    let state = (&raw mut SWITCH_STATE).cast::<PrivateState>();
    // SAFETY: This is the BSP's only write to the mapped, aligned MaybeUninit slot.
    unsafe {
        state.write(PrivateState {
            allocator,
            regions: boot.regions,
            tables,
            module,
        })
    };
    let stack_top = kernel_stack_bottom() + STACK_SIZE;
    // SAFETY: The bootstrap CPU owns this aligned stack. Both address spaces map the
    // kernel image, including the stack, state, entry code, GDT and IDT. This never returns.
    unsafe { x86::enter_address_space(root, stack_top, private_entry, state.cast()) }
}

extern "C" fn private_entry(expected_root: u64, state: *mut ()) -> ! {
    // SAFETY: Only the ring-zero switch trampoline calls this entry; PCID is disabled.
    let root = unsafe { x86::active_root() };
    assert_eq!(root, expected_root);
    // SAFETY: The BSP still owns the UART, and the writer on the old stack will never resume.
    let mut serial = unsafe { Serial::init() };
    writeln!(serial, "Paging: private CR3 0x{root:x} active").unwrap();
    // SAFETY: Only this ring-zero CPU calls the private entry after loading the TSS.
    let tr = unsafe { x86::task_register() };
    assert_eq!(tr, x86::TSS_SELECTOR);
    let emergency = double_fault_stack();
    writeln!(
        serial,
        "Exceptions: TR=0x{tr:x}, IST1=0x{:x}..0x{:x}",
        emergency.start, emergency.end
    )
    .unwrap();

    // SAFETY: _start moved this initialized kernel-owned state into the mapped slot for this entry.
    let PrivateState {
        mut allocator,
        regions,
        tables,
        module,
    } = unsafe { state.cast::<PrivateState>().read() };
    let loader_alias = tables.loader_alias;
    let table_frames = tables.used_frames;
    // SAFETY: This CPU stays on the verified root with interrupts masked through this entry.
    let mut window = unsafe { tables.activate() }.expect("cannot activate paging");
    let mut first = WindowFrame::new(allocator.allocate().expect("first scratch frame"));
    let mut second = WindowFrame::new(allocator.allocate().expect("second scratch frame"));
    verify_frame_window(&mut window, &mut first, &mut second);
    let window_frames = [first.start(), second.start()];
    writeln!(
        serial,
        "Frame window: 0x{FRAME_WINDOW_ADDRESS:x}, frames 0x{:x}/0x{:x}, verified",
        window_frames[0], window_frames[1],
    )
    .unwrap();

    let elf = match UserElf::parse(module) {
        Ok(elf) => elf,
        Err(reason) => {
            writeln!(serial, "User ELF rejected: {reason}").unwrap();
            if cfg!(feature = "smoke") {
                nova_hal::test_exit(0x18);
            }
            nova_hal::halt();
        }
    };
    writeln!(
        serial,
        "User ELF: entry=0x{:x} text={} data={} bss={}",
        elf.entry,
        elf.text.len(),
        elf.data.len(),
        elf.bss_bytes
    )
    .unwrap();
    if FRAME_PROBE {
        let frames = allocator.summary().usable_bytes / FRAME_SIZE;
        probe_frames(&mut allocator, regions, frames, table_frames, window_frames);
        writeln!(serial, "Frame probe: {frames} frames, exhausted").unwrap();
    }
    if cfg!(feature = "fault-double-probe") {
        let stack_top = emergency.start;
        writeln!(serial, "Double fault probe: rsp=0x{stack_top:x}").unwrap();
        // SAFETY: This terminal probe sets RSP above the unmapped guard. Vector
        // 8 uses the dedicated IST after the CPU fails to deliver #PF there.
        unsafe { x86::probe_double_fault(stack_top) };
    }
    if cfg!(feature = "fault-window-unmapped-probe") {
        writeln!(serial, "Fault probe: read 0x{FRAME_WINDOW_ADDRESS:x}").unwrap();
        window
            .with_frame(&mut first, |page| page.read_word(0).unwrap())
            .expect("warm scratch translation before removing it");
        // SAFETY: The window address is canonical and this terminal probe expects an unmapped read.
        unsafe { x86::probe_read(FRAME_WINDOW_ADDRESS) };
        panic!("retired scratch mapping remains accessible");
    }
    if cfg!(feature = "fault-window-execute-probe") {
        writeln!(serial, "Fault probe: execute 0x{FRAME_WINDOW_ADDRESS:x}").unwrap();
        window
            .with_frame(&mut first, |page| {
                page.write_word(0, 0xc3).unwrap(); // RET if execution protection fails.
                // SAFETY: This active NX mapping contains a RET instruction for this terminal probe.
                unsafe { x86::probe_instruction_fetch(FRAME_WINDOW_ADDRESS) };
            })
            .expect("map scratch frame for the instruction-fetch probe");
        panic!("writable scratch frame permitted an instruction fetch");
    }
    if cfg!(feature = "fault-write-probe") {
        let address = _start as *const () as u64;
        writeln!(serial, "Fault probe: write 0x{address:x}").unwrap();
        // SAFETY: _start is in the read-only kernel text in this terminal test.
        unsafe { x86::probe_write_protection(address) };
        panic!("kernel text permitted a supervisor write");
    }
    if cfg!(feature = "fault-unmapped-probe") {
        writeln!(serial, "Fault probe: read 0x{loader_alias:x}").unwrap();
        // SAFETY: The old alias is canonical. This terminal test expects it to be unmapped.
        unsafe { x86::probe_read(loader_alias) };
        panic!("the old loader alias is still mapped");
    }
    if cfg!(feature = "fault-execute-probe") {
        let address = (&raw const NX_PROBE).addr() as u64;
        writeln!(serial, "Fault probe: execute 0x{address:x}").unwrap();
        // SAFETY: The target is a RET byte on a kernel data page in this terminal test.
        unsafe { x86::probe_instruction_fetch(address) };
        panic!("kernel data permitted an instruction fetch");
    }
    if cfg!(feature = "panic-probe") {
        panic!("Genesis panic probe");
    }
    #[cfg(feature = "serial-console")]
    console::run(&mut serial, allocator.summary()).expect("serial console output failed");
    if cfg!(any(
        not(feature = "smoke"),
        feature = "user-probe",
        feature = "service-fault-probe",
        feature = "service-restart-probe",
        feature = "serial-console"
    )) {
        let template = tables
            .load_user(&mut window, &mut allocator, elf)
            .expect("cannot load user ELF");
        let count = if cfg!(any(
            not(feature = "smoke"),
            feature = "multi-service-probe",
            feature = "serial-console"
        )) {
            tasks::TASK_COUNT
        } else {
            2
        };
        let mut task_spaces = [const { None }; tasks::TASK_COUNT];
        for space in &mut task_spaces[..count] {
            *space = Some(
                template
                    .allocate(&mut allocator, &mut window)
                    .expect("cannot create task"),
            );
        }
        // SAFETY: This is the sole BSP launch. The TSS is installed, the scratch
        // window is empty, and every task root preserves the kernel mappings.
        unsafe { tasks::start(&mut serial, root, allocator, window, template, task_spaces) };
    }
    if cfg!(feature = "smoke") {
        nova_hal::test_exit(0x10);
    }
    nova_hal::halt()
}

fn verify_frame_window(
    window: &mut FrameWindow,
    first: &mut WindowFrame,
    second: &mut WindowFrame,
) {
    const FIRST_MARKER: u64 = 0x4e4f_5641_4652_414d;
    const SECOND_MARKER: u64 = 0x4557_494e_444f_5721;
    assert_ne!(first.start(), second.start());
    for (frame, marker) in [(&mut *first, FIRST_MARKER), (&mut *second, SECOND_MARKER)] {
        window
            .with_frame(frame, |page| {
                for index in 0..FRAME_WORDS {
                    assert_eq!(page.read_word(index).unwrap(), 0);
                }
                page.write_word(0, marker).unwrap();
                page.write_word(FRAME_WORDS - 1, !marker).unwrap();
                assert!(page.read_word(FRAME_WORDS).is_err());
                assert!(page.write_word(FRAME_WORDS, marker).is_err());
            })
            .expect("initialize scratch frame");
    }
    for (frame, marker) in [(first, FIRST_MARKER), (second, SECOND_MARKER)] {
        window
            .with_frame(frame, |page| {
                assert_eq!(page.read_word(0).unwrap(), marker);
                assert_eq!(page.read_word(FRAME_WORDS - 1).unwrap(), !marker);
            })
            .expect("reopen scratch frame");
    }
}

fn probe_frames(
    allocator: &mut FrameAllocator<'_>,
    regions: &[Region],
    frames: u64,
    bootstrap_frames: u64,
    window_frames: [u64; 2],
) {
    let mut remaining = regions
        .iter()
        .filter(|region| region.kind == nova_abi::USABLE)
        .flat_map(|region| (region.base..region.base + region.length).step_by(FRAME_SIZE as usize))
        .skip(bootstrap_frames as usize);
    let mut issued = bootstrap_frames;
    for physical in window_frames {
        assert_eq!(remaining.next(), Some(physical));
        issued += 1;
    }
    for expected in remaining {
        let frame = allocator.allocate().expect("premature frame exhaustion");
        assert_eq!(frame.start(), expected);
        issued += 1;
    }
    assert_eq!(issued, frames);
    assert!(allocator.allocate().is_none());
    assert!(allocator.allocate().is_none());
}

#[unsafe(no_mangle)]
extern "C" fn nova_exception_handler(
    vector: u64,
    error: u64,
    rip: u64,
    frame_rsp: u64,
    cs: u64,
    rax: u64,
) -> ! {
    let address = if vector == 14 {
        // SAFETY: The ring-zero assembly handler just delivered #PF. Read CR2 before emitting output.
        Some(unsafe { x86::fault_address() })
    } else {
        None
    };
    // SAFETY: The exception terminates the only CPU's current execution.
    let mut serial = unsafe { Serial::init() };
    if cs & 3 == 3 {
        tasks::terminal_trap(&mut serial, vector, error, rip, frame_rsp, rax, address);
    }
    if vector == x86::DOUBLE_FAULT_VECTOR {
        let _ = writeln!(
            serial,
            "FAULT: vector={vector} error=0x{error:x} frame_rsp=0x{frame_rsp:x}"
        );
    } else if let Some(address) = address {
        let _ = writeln!(
            serial,
            "FAULT: vector={vector} error=0x{error:x} rip=0x{rip:x} cr2=0x{address:x}"
        );
    } else {
        let _ = writeln!(
            serial,
            "FAULT: vector={vector} error=0x{error:x} rip=0x{rip:x}"
        );
    }
    if cfg!(feature = "smoke") {
        let status = if vector == x86::DOUBLE_FAULT_VECTOR {
            0x13
        } else {
            0x12
        };
        nova_hal::test_exit(status);
    }
    nova_hal::halt()
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    // SAFETY: Panic terminates the sole CPU's current execution. The interrupted writer never resumes.
    let mut serial = unsafe { Serial::init() };
    let _ = writeln!(serial, "PANIC: {info}");
    #[cfg(feature = "smoke")]
    nova_hal::test_exit(0x11);
    #[cfg(not(feature = "smoke"))]
    nova_hal::halt()
}
