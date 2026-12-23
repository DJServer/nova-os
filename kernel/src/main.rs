#![no_std]
#![no_main]

mod ap;
#[cfg(feature = "serial-console")]
mod console;
mod cpu;
mod cpusets;
mod cputime;
mod display;
#[cfg(feature = "hardware")]
mod hardware;
mod ipc;
mod paging;
#[cfg(feature = "serial-console")]
mod ram_programs;
mod scheduler_storage;
#[cfg(feature = "serial-console")]
mod storage;
mod tasks;

use core::{fmt::Write, mem::MaybeUninit, panic::PanicInfo};
use nova_abi::{
    FRAME_SIZE, FrameAllocator, Region,
    elf::{MAX_FILE_SIZE, Permission, UserElf},
};
use nova_boot::{BootFramebuffer, MAX_MEMORY_ENTRIES};
use nova_hal::{Serial, x86};
use paging::{
    FRAME_WINDOW_ADDRESS, FRAME_WORDS, FrameWindow, KernelPageTables, WindowFrame,
    double_fault_stack, framebuffer_virtual,
};

const STACK_SIZE: usize = 256 * 1024;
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

/// The bottom of the BSP's kernel stack of `STACK_SIZE` bytes, which the
/// linker script places above an unmapped guard page.
fn kernel_stack_bottom() -> usize {
    let stack = paging::kernel_stack();
    assert_eq!(stack.end - stack.start, STACK_SIZE as u64);
    stack.start as usize
}

/// The byte the boot code fills the unused kernel stack with, to measure
/// its deepest use.
const STACK_PAINT: u8 = 0xcd;

/// Fill the BSP's kernel stack below the current frame with `STACK_PAINT`.
///
/// # Safety
/// The caller runs on the BSP's kernel stack with interrupts masked, so
/// nothing lives below its frame.
unsafe fn paint_kernel_stack() {
    let bottom = kernel_stack_bottom();
    let here: usize;
    // SAFETY: Reading RSP has no side effects.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) here, options(nomem, nostack)) };
    let end = here - 512;
    for address in bottom..end {
        // SAFETY: The range lies in the mapped stack, below every live frame.
        unsafe {
            core::ptr::with_exposed_provenance_mut::<u8>(address).write_volatile(STACK_PAINT)
        };
    }
}

/// The most bytes of the BSP's kernel stack used since it was painted.
pub fn kernel_stack_peak() -> usize {
    let bottom = kernel_stack_bottom();
    let untouched = (bottom..bottom + STACK_SIZE)
        // SAFETY: The stack is mapped; a stale byte read is harmless.
        .take_while(|&address| unsafe {
            core::ptr::with_exposed_provenance::<u8>(address).read_volatile() == STACK_PAINT
        })
        .count();
    STACK_SIZE - untouched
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
#[cfg(feature = "serial-console")]
static mut HELLO_MODULE: [u8; MAX_FILE_SIZE] = [0; MAX_FILE_SIZE];
#[cfg(feature = "serial-console")]
static mut RAMFS_MODULE: [u8; nova_abi::ramfs::MAX_IMAGE_SIZE] =
    [0; nova_abi::ramfs::MAX_IMAGE_SIZE];

const MODULE_COUNT: usize = if cfg!(feature = "serial-console") {
    3
} else {
    1
};

struct PrivateState {
    allocator: FrameAllocator<'static>,
    regions: &'static [Region],
    tables: KernelPageTables,
    module: &'static [u8],
    framebuffer: Option<BootFramebuffer>,
    rsdp: Option<u64>,
    multiprocessor: Option<nova_boot::mp::Handoff>,
    local_apic: Option<x86::lapic::Mode>,
    #[cfg(feature = "serial-console")]
    network_dma: Option<u64>,
    #[cfg(feature = "serial-console")]
    storage_dma: Option<u64>,
    #[cfg(feature = "serial-console")]
    hello: Option<&'static [u8]>,
    #[cfg(feature = "serial-console")]
    ramfs: Option<&'static [u8]>,
    #[cfg(feature = "serial-console")]
    boot_options: nova_abi::boot_options::BootOptions,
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
    // SAFETY: Limine entered in long mode at ring zero with interrupts masked.
    #[cfg(feature = "hardware")]
    unsafe {
        x86::normalize_paging_mode()
    };
    // SAFETY: Limine entered in long mode at ring zero.
    unsafe { x86::check_paging_mode() }.expect("unsupported paging state");
    let storage = &raw mut BOOT_REGIONS;
    // SAFETY: Only this entry uses the buffer, on the sole active CPU before interrupts.
    // Limine owns the handoff and loader memory remains reserved while it is copied.
    let boot = unsafe { nova_boot::boot_info(&mut *storage) }.expect("invalid boot information");
    #[cfg(feature = "hardware")]
    // SAFETY: The handoff and the loader's mapping of the screen are live,
    // and this is the only running CPU.
    unsafe {
        if let Some(screen) = nova_boot::framebuffer(boot.regions, boot.direct_map_offset) {
            hardware::record_screen(screen, boot.direct_map_offset + screen.physical);
        }
    }
    // SAFETY: The optional loader response is still mapped at this point.
    let rsdp = unsafe { nova_boot::rsdp_physical() };
    #[cfg(feature = "serial-console")]
    let boot_options = {
        let mut line = [0; nova_boot::COMMAND_LINE_BYTES];
        // SAFETY: The optional loader response and its string are still
        // mapped through the loader root; the copy ends before the switch.
        let length = unsafe { nova_boot::command_line(&mut line) };
        nova_abi::boot_options::BootOptions::parse(&line[..length])
    };
    // SAFETY: The loader root still maps the bootloader's reserved descriptors.
    let multiprocessor = unsafe { nova_boot::mp::capture(boot.regions, boot.direct_map_offset) };
    #[cfg(feature = "hardware")]
    let multiprocessor = multiprocessor.map(|mut handoff| {
        if let Some(limit) = boot_options.cpus {
            handoff.limit(limit, x86::smt_shift());
        }
        handoff
    });
    let secondary_count = multiprocessor
        .as_ref()
        .map_or(0, |handoff| handoff.secondaries().count());
    // A physical machine needs the APIC for the BSP's tick as well.
    let local_apic = if secondary_count == 0 && !cfg!(feature = "hardware") {
        None
    } else {
        // SAFETY: This is the BSP at ring zero. Capture an enabled x2APIC, or
        // only an xAPIC aperture outside all described RAM and the live
        // framebuffer.
        unsafe { x86::lapic::enabled_mode() }.filter(|mode| match *mode {
            x86::lapic::Mode::Xapic(base) => {
                nova_abi::acpi::xapic_page_available(base, boot.regions)
            }
            x86::lapic::Mode::X2apic => true,
        })
    };
    let module_storage = &raw mut USER_MODULE;
    // SAFETY: This is the BSP's only write to disjoint kernel-owned storage.
    // The trusted Limine module bytes still have their loader mapping here.
    let module = unsafe { nova_boot::copy_user_module(&mut *module_storage, 0, MODULE_COUNT) }
        .expect("invalid boot module");
    #[cfg(feature = "serial-console")]
    let hello = {
        let storage = &raw mut HELLO_MODULE;
        // SAFETY: This buffer is disjoint from the first module and copied before changing roots.
        match unsafe { nova_boot::copy_user_module(&mut *storage, 1, MODULE_COUNT) } {
            Ok(bytes) => Some(bytes),
            Err(reason) => {
                writeln!(serial, "Hello module rejected: {reason}").unwrap();
                None
            }
        }
    };
    #[cfg(feature = "serial-console")]
    let ramfs = {
        let storage = &raw mut RAMFS_MODULE;
        // SAFETY: This kernel buffer is disjoint from both ELF module buffers.
        // The BSP reads the trusted loader mapping before changing roots.
        match unsafe { nova_boot::copy_user_module(&mut *storage, 2, MODULE_COUNT) } {
            Ok(bytes) => Some(bytes),
            Err(reason) => {
                writeln!(serial, "RAM filesystem module rejected: {reason}").unwrap();
                None
            }
        }
    };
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

    // SAFETY: The trusted Limine response and the copied memory map are still
    // accessible through the loader root. The handoff supplied this HHDM offset.
    let framebuffer = unsafe { nova_boot::framebuffer(boot.regions, boot.direct_map_offset) };
    // SAFETY: The Limine direct map is active and the bootstrap allocator owns the usable frames.
    let tables = unsafe {
        KernelPageTables::build(
            &mut allocator,
            &boot.kernel,
            boot.direct_map_offset,
            framebuffer,
            secondary_count,
            local_apic.and_then(|mode| match mode {
                x86::lapic::Mode::Xapic(base) => Some(base),
                x86::lapic::Mode::X2apic => None,
            }),
        )
    }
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
            framebuffer,
            rsdp,
            multiprocessor,
            local_apic,
            #[cfg(feature = "serial-console")]
            network_dma: console::network_dma(&boot.kernel),
            #[cfg(feature = "serial-console")]
            storage_dma: storage::dma_physical(&boot.kernel),
            #[cfg(feature = "serial-console")]
            hello,
            #[cfg(feature = "serial-console")]
            ramfs,
            #[cfg(feature = "serial-console")]
            boot_options,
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
    // The loader's mapping is gone. The page offset is the only variable part.
    #[cfg(feature = "hardware")]
    // SAFETY: `_start` initialized this state, and only its Copy field is read.
    if let Some(screen) = unsafe { (*state.cast::<PrivateState>()).framebuffer } {
        hardware::move_screen(framebuffer_virtual(screen.physical));
    }
    // SAFETY: The BSP alone entered the new root with writable, dedicated
    // scheduler pages. AP startup and task publication have not begun.
    unsafe { scheduler_storage::initialize() };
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
    // SAFETY: The BSP runs on its kernel stack with interrupts masked.
    unsafe { paint_kernel_stack() };

    // SAFETY: _start moved this initialized kernel-owned state into the mapped slot for this entry.
    let PrivateState {
        mut allocator,
        regions,
        tables,
        module,
        framebuffer,
        rsdp,
        multiprocessor,
        local_apic,
        #[cfg(feature = "serial-console")]
        network_dma,
        #[cfg(feature = "serial-console")]
        storage_dma,
        #[cfg(feature = "serial-console")]
        hello,
        #[cfg(feature = "serial-console")]
        ramfs,
        #[cfg(feature = "serial-console")]
        boot_options,
    } = unsafe { state.cast::<PrivateState>().read() };
    let loader_alias = tables.loader_alias;
    let table_frames = tables.used_frames;
    let recycled_pages = tables.recycled_pages;
    let scheduler_pages = scheduler_storage::pages(paging::object_layout()) as u64;
    writeln!(serial, "Scheduler storage: {scheduler_pages} frames").unwrap();
    #[cfg(feature = "serial-console")]
    let display = tables.display;
    // SAFETY: This CPU stays on the verified root with interrupts masked through this entry.
    let mut window = unsafe { tables.activate() }.expect("cannot activate paging");
    // SAFETY: The private root that maps the storage is active on the BSP,
    // and this is the storage's only hand-out.
    let storage = unsafe { tables.recycled_storage() };
    assert!(
        allocator.extend_recycled(storage),
        "recycled storage attached twice"
    );
    writeln!(
        serial,
        "Frame pool: {} returned frames, {recycled_pages} storage pages",
        allocator.recycled_capacity()
    )
    .unwrap();
    #[cfg(feature = "hardware")]
    let framebuffer = {
        if let Some(screen) = framebuffer {
            // SAFETY: As for the ordinary screen below. The console owns it
            // from here on, and only this CPU runs.
            unsafe {
                console::open_screen(nova_hal::framebuffer::Framebuffer::new(
                    framebuffer_virtual(screen.physical),
                    screen.layout,
                ))
            };
        }
        // SAFETY: The BSP alone runs, with interrupts masked and no task.
        unsafe { cputime::calibrate(&mut serial) };
        None::<BootFramebuffer>
    };
    let topology = cpu::discover(&mut window, regions, rsdp, &mut serial);
    // SAFETY: This is the BSP's only release point, with the private root
    // active and the loader's handoff and stacks still permanently reserved.
    let ready_ap = unsafe {
        ap::launch(
            &mut window,
            &mut allocator,
            root,
            topology.as_ref(),
            multiprocessor.as_ref(),
            local_apic,
            &mut serial,
        )
    };
    #[cfg(not(feature = "serial-console"))]
    let _ = topology;
    let mut screen = framebuffer.map(|framebuffer| {
        // SAFETY: This bootstrap root maps the validated, exclusive framebuffer
        // extent. This entry runs on the BSP with interrupts still masked.
        unsafe {
            nova_hal::framebuffer::Framebuffer::new(
                framebuffer_virtual(framebuffer.physical),
                framebuffer.layout,
            )
        }
    });
    if let Some(screen) = &mut screen {
        display::draw_start_screen(screen);
        let (width, height) = screen.dimensions();
        writeln!(serial, "Framebuffer: {width}x{height} RGB32 screen drawn").unwrap();
    } else {
        writeln!(serial, "Framebuffer: unavailable").unwrap();
    }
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
                // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
                unsafe { nova_hal::test_exit(0x18) }
            }
            nova_hal::halt();
        }
    };
    writeln!(
        serial,
        "User ELF: entry=0x{:x} text={} data={} bss={}",
        elf.entry,
        elf.segments()
            .filter(|s| s.permission == Permission::Execute)
            .map(|s| s.bytes.len())
            .sum::<usize>(),
        elf.segments()
            .filter(|s| s.permission == Permission::Write)
            .map(|s| s.bytes.len())
            .sum::<usize>(),
        elf.segments()
            .filter(|s| s.permission == Permission::Write)
            .map(|s| s.memory_bytes - s.bytes.len())
            .sum::<usize>()
    )
    .unwrap();
    if FRAME_PROBE {
        let frames = allocator.summary().usable_bytes / FRAME_SIZE;
        let returned = probe_frames(
            &mut allocator,
            regions,
            frames,
            table_frames + recycled_pages + scheduler_pages,
            window_frames,
        );
        writeln!(
            serial,
            "Frame probe: {frames} frames, exhausted, {returned} returned and reissued"
        )
        .unwrap();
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
        if let Some(ap) = ready_ap {
            ap::verify_task_residency(
                &ap,
                root,
                &template,
                &mut allocator,
                &mut window,
                &mut serial,
            );
            ap::verify_user_dispatch(&ap, &template, &mut allocator, &mut window, &mut serial);
            ap::verify_run_queue(&ap, &template, &mut allocator, &mut window, &mut serial);
            ap::verify_system_calls(&ap, &template, &mut allocator, &mut window, &mut serial);
            ap::verify_ipc(&ap, &template, &mut allocator, &mut window, &mut serial);
            // Probe builds check the ordinary task runtime from an AP while
            // each program runs (ADR 0111).
            if cfg!(all(feature = "serial-console", feature = "smoke")) {
                ap::observer::enable();
            }
            // Idle APs run the user time of ordinary tasks from now on
            // (ADR 0112).
            ap::loans::enable();
        }
        #[cfg(feature = "serial-console")]
        let hello = hello.and_then(|bytes| match UserElf::parse(bytes) {
            Ok(elf) => {
                writeln!(serial, "Hello ELF: entry=0x{:x}", elf.entry).unwrap();
                Some(
                    tables
                        .load_user(&mut window, &mut allocator, elf)
                        .expect("cannot load hello ELF"),
                )
            }
            Err(reason) => {
                writeln!(serial, "Hello ELF rejected: {reason}").unwrap();
                None
            }
        });
        #[cfg(not(feature = "serial-console"))]
        let hello = None;
        #[cfg(feature = "serial-console")]
        let ramfs = ramfs.and_then(|bytes| {
            ram_programs::RamPrograms::load(
                bytes,
                &tables,
                &mut allocator,
                &mut window,
                &mut serial,
            )
        });
        let programs = tasks::Programs::new(
            root,
            allocator,
            window,
            template,
            hello,
            #[cfg(feature = "serial-console")]
            ramfs,
            #[cfg(feature = "serial-console")]
            display,
        );
        #[cfg(feature = "serial-console")]
        {
            // SAFETY: The BSP still owns the framebuffer and controller. No
            // console access or task interrupts are live before initialization.
            unsafe {
                // A physical machine's disks are not this image's to touch.
                if !cfg!(feature = "hardware") {
                    storage::initialize(&mut serial, storage_dma);
                }
                console::initialize(screen, network_dma, topology);
            }
            console::enter(&mut serial, programs, boot_options);
        }
        #[cfg(not(feature = "serial-console"))]
        {
            let count = if cfg!(any(not(feature = "smoke"), feature = "multi-service-probe")) {
                tasks::TASK_COUNT
            } else {
                2
            };
            // SAFETY: This is the first launch on the BSP. The kernel root,
            // TSS and empty scratch window are active, with interrupts masked.
            unsafe { tasks::start(&mut serial, programs, tasks::Program::Demo, count) };
        }
    }
    if cfg!(feature = "smoke") {
        // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
        unsafe { nova_hal::test_exit(0x10) }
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
) -> u64 {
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
    // Every frame the probe takes goes straight back to the recycled pool,
    // which must hold all of them (ADR 0102). The probe never maps them.
    let mut probed = 0;
    for expected in remaining {
        let frame = allocator
            .allocate_untouched()
            .expect("premature frame exhaustion");
        assert_eq!(frame.start(), expected);
        // SAFETY: The allocator just issued this frame, and nothing maps or
        // refers to it.
        unsafe { allocator.release(frame) }.unwrap_or_else(|_| panic!("recycled pool full"));
        issued += 1;
        probed += 1;
    }
    assert_eq!(issued, frames);
    assert!(allocator.allocate_untouched().is_none());
    assert_eq!(allocator.recycled_frames() as u64, probed);
    // They come back last in, first out: the highest usable frames first.
    let descending = regions
        .iter()
        .rev()
        .filter(|region| region.kind == nova_abi::USABLE)
        .flat_map(|region| {
            (0..region.length / FRAME_SIZE)
                .rev()
                .map(move |page| region.base + page * FRAME_SIZE)
        })
        .take(probed as usize);
    for expected in descending {
        let frame = allocator.allocate().expect("a returned frame");
        assert_eq!(frame.start(), expected);
    }
    assert!(allocator.allocate().is_none());
    assert!(allocator.allocate().is_none());
    probed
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
    #[cfg(feature = "hardware")]
    hardware::failure(format_args!(
        "FAULT: vector={vector} error=0x{error:x} rip=0x{rip:x} cs=0x{cs:x} cr2=0x{:x}",
        address.unwrap_or(0)
    ));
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
        // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
        unsafe { nova_hal::test_exit(status) }
    }
    nova_hal::halt()
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    #[cfg(feature = "hardware")]
    hardware::failure(format_args!("PANIC: {info}"));
    // SAFETY: Boot has configured COM1. Do not reset another CPU's UART
    // state during a panic. A busy transmitter can drop this diagnostic.
    let mut serial = unsafe { Serial::use_initialized() };
    let _ = serial.panic_line(format_args!("PANIC: {info}\n"));
    // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
    #[cfg(feature = "smoke")]
    unsafe {
        nova_hal::test_exit(0x11);
    }
    #[cfg(not(feature = "smoke"))]
    nova_hal::halt()
}
