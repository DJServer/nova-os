#![no_std]
#![no_main]

mod paging;

use core::{fmt::Write, panic::PanicInfo};
use nova_abi::{FRAME_SIZE, FrameAllocator, Region};
use nova_boot::MAX_MEMORY_ENTRIES;
use nova_hal::{Serial, x86};
use paging::KernelPageTables;

const STACK_SIZE: usize = 64 * 1024;
const FRAME_PROBE: bool = cfg!(all(
    feature = "smoke",
    not(any(
        feature = "panic-probe",
        feature = "fault-write-probe",
        feature = "fault-unmapped-probe",
        feature = "fault-execute-probe"
    ))
));

#[repr(align(16))]
struct KernelStack {
    _bytes: [u8; STACK_SIZE],
}

static mut KERNEL_STACK: KernelStack = KernelStack {
    _bytes: [0; STACK_SIZE],
};

#[unsafe(link_section = ".data.nova_nx_probe")]
static NX_PROBE: u8 = 0xc3; // RET, used only if the instruction fetch unexpectedly succeeds.

static mut BOOT_REGIONS: [Region; MAX_MEMORY_ENTRIES] = [Region {
    base: 0,
    length: 0,
    kind: 0,
}; MAX_MEMORY_ENTRIES];

/// # Safety
/// Limine enters once on the bootstrap CPU with a valid handoff and masked interrupts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start() -> ! {
    // SAFETY: Limine starts the BSP with interrupts masked. No other CPU uses COM1.
    let mut serial = unsafe { Serial::init() };
    writeln!(serial, "NovaOS {} x86_64", env!("CARGO_PKG_VERSION")).unwrap();
    // SAFETY: Only this CPU is active at ring zero, with interrupts masked.
    unsafe { x86::install_exception_tables() };
    // SAFETY: Limine entered in long mode at ring zero.
    unsafe { x86::check_paging_mode() }.expect("unsupported paging state");
    let storage = &raw mut BOOT_REGIONS;
    // SAFETY: Only this entry uses the buffer, on the sole active CPU before interrupts.
    // Limine owns the handoff and loader memory remains reserved while it is copied.
    let boot = unsafe { nova_boot::boot_info(&mut *storage) }.expect("invalid boot information");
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
    assert_ne!(old_root, tables.root);
    writeln!(
        serial,
        "Paging: loader CR3 0x{old_root:x}, {} table frames",
        tables.used_frames
    )
    .unwrap();
    if FRAME_PROBE {
        probe_frames(allocator, boot.regions, frames, tables.used_frames);
        writeln!(serial, "Frame probe: {frames} frames, exhausted").unwrap();
    }

    let stack_top = (&raw mut KERNEL_STACK).addr() + STACK_SIZE;
    // SAFETY: The bootstrap CPU owns this aligned stack. Both address spaces map the
    // kernel image, including the stack, entry code, GDT and IDT. This call never returns.
    unsafe { x86::enter_address_space(tables.root, stack_top, private_entry, tables.loader_alias) }
}

extern "C" fn private_entry(expected_root: u64, loader_alias: u64) -> ! {
    // SAFETY: Only the ring-zero switch trampoline calls this entry; PCID is disabled.
    let root = unsafe { x86::active_root() };
    assert_eq!(root, expected_root);
    // SAFETY: The BSP still owns the UART, and the writer on the old stack will never resume.
    let mut serial = unsafe { Serial::init() };
    writeln!(serial, "Paging: private CR3 0x{root:x} active").unwrap();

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
    if cfg!(feature = "smoke") {
        nova_hal::test_exit(0x10);
    }
    nova_hal::halt()
}

fn probe_frames(
    mut allocator: FrameAllocator<'_>,
    regions: &[Region],
    frames: u64,
    table_frames: u64,
) {
    let remaining = regions
        .iter()
        .filter(|region| region.kind == nova_abi::USABLE)
        .flat_map(|region| (region.base..region.base + region.length).step_by(FRAME_SIZE as usize))
        .skip(table_frames as usize);
    let mut issued = table_frames;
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
extern "C" fn nova_exception_handler(vector: u64, error: u64, rip: u64) -> ! {
    let address = if vector == 14 {
        // SAFETY: The ring-zero assembly handler just delivered #PF. Read CR2 before emitting output.
        Some(unsafe { x86::fault_address() })
    } else {
        None
    };
    // SAFETY: The exception terminates the only CPU's current execution.
    let mut serial = unsafe { Serial::init() };
    if let Some(address) = address {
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
        nova_hal::test_exit(0x12);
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
