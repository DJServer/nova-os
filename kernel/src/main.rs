#![no_std]
#![no_main]
use core::{fmt::Write, panic::PanicInfo};
use nova_hal::Serial;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // SAFETY: Limine starts the BSP with interrupts masked. No other CPU uses COM1.
    let mut serial = unsafe { Serial::init() };
    writeln!(serial, "NovaOS {} x86_64", env!("CARGO_PKG_VERSION")).unwrap();
    // SAFETY: Entry is exclusively via Limine and Genesis never reclaims loader memory.
    let map = unsafe { nova_boot::memory_summary() }.expect("invalid boot information");
    writeln!(
        serial,
        "Memory map: {} entries, {} usable bytes",
        map.entries, map.usable_bytes
    )
    .unwrap();
    #[cfg(feature = "panic-probe")]
    panic!("Genesis panic probe");
    #[cfg(all(feature = "smoke", not(feature = "panic-probe")))]
    nova_hal::test_exit(0x10);
    #[cfg(not(feature = "smoke"))]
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
