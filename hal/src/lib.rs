#![no_std]
use core::{
    arch::asm,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

pub mod ata;
pub mod framebuffer;
#[cfg(feature = "hardware")]
pub mod hardware;
pub mod keyboard;
mod pci;
pub mod rtc;
mod transmit;
pub mod virtio_blk;
pub mod virtio_net;
pub mod x86;

const COM1: u16 = 0x3f8;
const DATA_READY: u8 = 1;
const RECEIVE_ERRORS: u8 = 0x1e;
const TRANSMIT_READY: u8 = 0x20;
/// Bound the wait even when the interrupted writer cannot resume.
const TRANSMIT_LOCK_POLLS: u32 = 1 << 24;

/// Set while one formatted write to COM1 is in progress, so that the
/// formatted writes of different CPUs never interleave (ADR 0111).
static TRANSMITTING: transmit::Transmitter = transmit::Transmitter::new();

/// Lines written by the kernel lock's holder (ADR 0177, deferred serial
/// output). The holder produces and the active transmitter consumes.
static BACKLOG: transmit::Backlog<{ 32 * 1024 }> = transmit::Backlog::new();
/// The descriptor table address of the CPU that defers its lines, or zero.
/// Every CPU loads its own table, so only this CPU can match its value.
static DEFERRING: AtomicU64 = AtomicU64::new(0);

/// Queue this CPU's formatted lines until [`resume_output`]. One CPU may
/// defer at a time.
///
/// # Safety
/// The caller holds the kernel lock with interrupts masked, loaded its own
/// descriptor tables, and calls [`resume_output`] before releasing the lock.
pub unsafe fn defer_output() {
    DEFERRING.store(x86::descriptor_table(), Ordering::Relaxed);
}

/// End the deferral of the CPU that holds the kernel lock.
pub fn resume_output() {
    DEFERRING.store(0, Ordering::Relaxed);
}

fn deferring() -> bool {
    let owner = DEFERRING.load(Ordering::Relaxed);
    owner != 0 && owner == x86::descriptor_table()
}

// Byte port accesses omit `nomem`: device resets and status writes start or
// stop DMA, so the compiler must not move memory accesses across them.
fn output(port: u16, value: u8) {
    // SAFETY: The HAL calls this at ring zero with a port defined by the target PC.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nostack, preserves_flags)) }
}
fn input(port: u16) -> u8 {
    let value;
    // SAFETY: The HAL calls this at ring zero with a readable port on the target PC.
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nostack, preserves_flags)) }
    value
}

pub struct SerialReceiveError;

pub struct Serial {
    receive_error: bool,
}
impl Serial {
    /// # Safety
    /// Caller exclusively controls COM1 on the bootstrap CPU with interrupts disabled.
    pub unsafe fn init() -> Self {
        #[cfg(feature = "hardware")]
        hardware::detect();
        for (offset, value) in [(1, 0), (3, 0x80), (0, 1), (1, 0), (3, 3), (2, 0xc7), (4, 3)] {
            output(COM1 + offset, value);
        }
        Self {
            receive_error: false,
        }
    }

    /// # Safety
    /// COM1 is configured, and the caller runs at ring zero with interrupts
    /// masked. Any CPU may write: each formatted write holds the transmit
    /// lock. Only the BSP receives.
    pub unsafe fn use_initialized() -> Self {
        Self {
            receive_error: false,
        }
    }

    fn line_status(&mut self) -> u8 {
        let status = input(COM1 + 5);
        // Reading line status can clear error bits. Preserve errors seen during output.
        self.receive_error |= status & RECEIVE_ERRORS != 0;
        status
    }

    pub fn poll_byte(&mut self) -> Option<Result<u8, SerialReceiveError>> {
        #[cfg(feature = "hardware")]
        if !hardware::present() {
            return None;
        }
        let ready = self.line_status() & DATA_READY != 0;
        if core::mem::take(&mut self.receive_error) {
            if ready {
                input(COM1);
            }
            return Some(Err(SerialReceiveError));
        }
        ready.then(|| Ok(input(COM1)))
    }
}
impl Serial {
    pub fn panic_line(&mut self, args: fmt::Arguments<'_>) -> fmt::Result {
        self.transmit(|serial| transmit::diagnostic(serial, args))
    }

    /// Run `write` while holding the transmit lock, so that another CPU's
    /// formatted message cannot land inside what it writes. `write` must not
    /// use `write_fmt`, which takes the lock again.
    pub fn transmit(&mut self, write: impl FnOnce(&mut Self) -> fmt::Result) -> fmt::Result {
        TRANSMITTING
            .try_with(TRANSMIT_LOCK_POLLS, || {
                // Earlier lines go first. A failed device fails `write` too.
                let _ = BACKLOG.drain(usize::MAX, |byte| self.send(byte));
                write(self)
            })
            .unwrap_or(Err(fmt::Error))
    }

    /// Send every line queued so far. Call without the kernel lock.
    pub fn flush(&mut self) {
        if !BACKLOG.is_empty() {
            let _ = self.transmit(|_| Ok(()));
        }
    }

    /// Send up to `limit` queued bytes unless another CPU is transmitting.
    /// A CPU whose task a lock holder may recall must not wait for COM1.
    pub fn try_flush(&mut self, limit: usize) {
        if !BACKLOG.is_empty() {
            TRANSMITTING.try_with(1, || {
                let _ = BACKLOG.drain(limit, |byte| self.send(byte));
            });
        }
    }

    fn send(&mut self, byte: u8) -> fmt::Result {
        #[cfg(feature = "hardware")]
        {
            hardware::copy(byte);
            if !hardware::present() {
                return Ok(());
            }
        }
        let mut budget = 100_000;
        while self.line_status() & TRANSMIT_READY == 0 {
            if budget == 0 {
                #[cfg(feature = "hardware")]
                {
                    // The screen carries the output of these images.
                    hardware::remove();
                    return Ok(());
                }
                #[cfg(not(feature = "hardware"))]
                return Err(fmt::Error);
            }
            budget -= 1;
            core::hint::spin_loop();
        }
        output(COM1, byte);
        Ok(())
    }
}

impl fmt::Write for Serial {
    /// Write one formatted message, such as one `writeln!` line, while
    /// holding the transmit lock. Under the kernel lock, queue it instead.
    /// A full queue falls back to a direct write, which sends the queue first.
    fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> fmt::Result {
        if deferring() && BACKLOG.push(arguments) {
            return Ok(());
        }
        // `fmt::write` reaches only `write_str`, never this method again.
        self.transmit(|serial| fmt::write(serial, arguments))
    }

    fn write_str(&mut self, s: &str) -> fmt::Result {
        s.bytes().try_for_each(|byte| self.send(byte))
    }
}
/// Report `value` to QEMU's `isa-debug-exit` device and halt.
///
/// # Safety
/// Only a test build that runs under QEMU with `isa-debug-exit` at port
/// `0xf4` may call this. On other machines that port can decode another device.
pub unsafe fn test_exit(value: u8) -> ! {
    output(0xf4, value);
    halt()
}
pub fn halt() -> ! {
    loop {
        // SAFETY: Ring zero. This CPU's interrupts stay masked across halt and wakeup.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) }
    }
}

#[cfg(feature = "benchmark")]
pub mod metrics;

#[cfg(feature = "storage-progress")]
pub mod progress;
