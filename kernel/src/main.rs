#![no_std]
#![no_main]
use core::{fmt::Write, panic::PanicInfo};
use nova_abi::{FRAME_SIZE, FrameAllocator, Region};
use nova_boot::MAX_MEMORY_ENTRIES;
use nova_hal::Serial;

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
    let storage = &raw mut BOOT_REGIONS;
    // SAFETY: Only this entry uses the buffer, on the sole active CPU before interrupts.
    // Limine owns the handoff and loader memory remains reserved while it is copied.
    let boot = unsafe { nova_boot::boot_info(&mut *storage) }.expect("invalid boot information");
    let allocator =
        FrameAllocator::new(boot.regions, boot.kernel).expect("invalid physical memory map");
    let map = allocator.summary();
    writeln!(
        serial,
        "Memory map: {} entries, {} usable bytes",
        map.entries, map.usable_bytes
    )
    .unwrap();
    let frames = map.usable_bytes / FRAME_SIZE;
    writeln!(serial, "Frame allocator: {frames} frames available").unwrap();
    #[cfg(feature = "panic-probe")]
    panic!("Genesis panic probe");
    #[cfg(all(feature = "smoke", not(feature = "panic-probe")))]
    {
        probe_frames(allocator, boot.regions, frames);
        writeln!(serial, "Frame probe: {frames} frames, exhausted").unwrap();
        nova_hal::test_exit(0x10);
    }
    #[cfg(not(feature = "smoke"))]
    nova_hal::halt()
}

#[cfg(all(feature = "smoke", not(feature = "panic-probe")))]
fn probe_frames(mut allocator: FrameAllocator<'_>, regions: &[Region], frames: u64) {
    let mut issued = 0;
    for region in regions
        .iter()
        .filter(|region| region.kind == nova_abi::USABLE)
    {
        for expected in (region.base..region.base + region.length).step_by(FRAME_SIZE as usize) {
            let frame = allocator.allocate().expect("premature frame exhaustion");
            assert_eq!(frame.start(), expected);
            issued += 1;
        }
    }
    assert_eq!(issued, frames);
    assert!(allocator.allocate().is_none());
    assert!(allocator.allocate().is_none());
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
