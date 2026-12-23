//! Support for the fixed-work image on physical machines (ADR 0180, hardware image). The
//! screen replaces COM1, which is often absent, and the BSP's local APIC
//! replaces the PIT, which firmware often stops.

use core::{
    fmt::{self, Write},
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

use nova_abi::{framebuffer::Layout, paint::draw_text};
use nova_boot::BootFramebuffer;
use nova_hal::{Serial, framebuffer::Framebuffer, x86};

/// Ten milliseconds of QEMU's 1 GHz APIC clock divided by 16, the unit of
/// the kernel's timer constants.
const NOMINAL: u64 = 625_000;
/// This machine's APIC timer ticks in ten milliseconds.
static APIC_TICKS: AtomicU32 = AtomicU32::new(NOMINAL as u32);

/// Measure the APIC timer against the TSC and give the BSP its tick.
///
/// # Safety
/// The BSP alone, at ring zero with interrupts masked, after its APIC mode
/// was confirmed and before anything starts a timer.
pub unsafe fn measure_apic_timer(output: &mut impl Write) {
    let window = crate::cputime::hz() / u64::from(x86::TIMER_HZ);
    if window == 0 {
        return;
    }
    // SAFETY: As the caller guarantees. A frequency implies a TSC.
    let ticks = unsafe {
        let apic = crate::ap::this_apic();
        let ticks = apic.count_during(|| {
            let start = x86::tsc::read();
            while x86::tsc::read().wrapping_sub(start) < window {
                core::hint::spin_loop();
            }
        });
        if ticks != 0 {
            x86::use_apic_timer(&apic, ticks);
        }
        ticks
    };
    if ticks != 0 {
        // No AP runs yet, so every later reader sees the final value.
        APIC_TICKS.store(ticks, Ordering::Release);
    }
    writeln!(output, "APIC timer: {ticks} ticks in 10 ms.").unwrap();
}

pub fn timer_ticks(nominal: u32) -> u32 {
    let ticks = u64::from(nominal) * u64::from(APIC_TICKS.load(Ordering::Relaxed)) / NOMINAL;
    ticks.clamp(1, u64::from(u32::MAX)) as u32
}

// Where a failure is drawn. The BSP writes the layout once in `_start`,
// before any other CPU runs, and publishes it with a nonzero base.
static BASE: AtomicU64 = AtomicU64::new(0);
static mut LAYOUT: Option<Layout> = None;

/// Record the loader's screen for [`failure`].
///
/// # Safety
/// Call once on the BSP before any other CPU runs. `base` maps the screen.
pub unsafe fn record_screen(screen: BootFramebuffer, base: u64) {
    // SAFETY: No other CPU runs and nothing has read the layout.
    unsafe { (&raw mut LAYOUT).write(Some(screen.layout)) };
    BASE.store(base, Ordering::Release);
}

/// The screen moved to `base` with the switch to the private root.
pub fn move_screen(base: u64) {
    if BASE.load(Ordering::Relaxed) != 0 {
        BASE.store(base, Ordering::Release);
    }
}

/// Draw a final message over the top of the screen, from any CPU.
pub fn failure(message: fmt::Arguments<'_>) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    // SAFETY: The nonzero base published the layout, which never changes.
    let Some(layout) = (unsafe { (&raw const LAYOUT).read() }) else {
        return;
    };
    // SAFETY: Every root maps the screen here. The reporting CPU stops after
    // this. Another CPU may still draw, which can only garble the picture.
    let mut screen = unsafe { Framebuffer::new(base, layout) };
    let (width, height) = screen.dimensions();
    let scale = if width >= 640 { 2 } else { 1 };
    screen.fill_rect(0, 0, width, (100 * scale).min(height), 0x80_00_00);
    let mut banner = Banner {
        columns: (width / (6 * scale)).saturating_sub(2).max(1),
        screen,
        scale,
        position: 0,
    };
    let _ = banner.write_fmt(message);
}

struct Banner {
    screen: Framebuffer,
    scale: usize,
    columns: usize,
    position: usize,
}

impl Write for Banner {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                self.position = self.position.next_multiple_of(self.columns);
                continue;
            }
            let (row, column) = (self.position / self.columns, self.position % self.columns);
            let (x, y) = ((1 + column) * 6 * self.scale, (1 + row) * 9 * self.scale);
            draw_text(&mut self.screen, x, y, self.scale, 0xff_ff_ff, &[byte]);
            self.position += 1;
        }
        Ok(())
    }
}

/// Describe the machine above the results.
pub fn describe(output: &mut impl Write, memory: u64, cpus: (usize, usize)) -> fmt::Result {
    let name = nova_hal::hardware::processor_name();
    let name = core::str::from_utf8(&name).unwrap_or("");
    write!(
        output,
        "NovaOS fixed work\r\nProcessor: {}\r\n\
         CPUs: {} of {} in use, {} hardware threads per core at most\r\n\
         Memory: {} MiB usable, TSC {} kHz, APIC timer {} ticks in 10 ms\r\n",
        name.trim_matches(['\0', ' ']),
        cpus.0,
        cpus.1,
        1_u32 << x86::smt_shift(),
        memory >> 20,
        crate::cputime::hz() / 1000,
        APIC_TICKS.load(Ordering::Relaxed),
    )
}

/// Leave the last screen for the operator to record.
pub fn finish(serial: &mut Serial) -> ! {
    use crate::console::Terminal;
    let _ = Terminal(serial)
        .write_str("Record this screen. Then restart and select the next CPU count.\r\n");
    nova_hal::halt()
}
