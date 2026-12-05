#![no_std]
use core::{arch::asm, fmt};

pub mod ata;
pub mod framebuffer;
pub mod keyboard;
mod pci;
pub mod rtc;
pub mod virtio_blk;
pub mod virtio_net;
pub mod x86;

const COM1: u16 = 0x3f8;
const DATA_READY: u8 = 1;
const RECEIVE_ERRORS: u8 = 0x1e;
const TRANSMIT_READY: u8 = 0x20;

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
        for (offset, value) in [(1, 0), (3, 0x80), (0, 1), (1, 0), (3, 3), (2, 0xc7), (4, 3)] {
            output(COM1 + offset, value);
        }
        Self {
            receive_error: false,
        }
    }

    /// # Safety
    /// The BSP must exclusively own the configured COM1 with interrupts masked.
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
impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            let mut budget = 100_000;
            while self.line_status() & TRANSMIT_READY == 0 {
                if budget == 0 {
                    return Err(fmt::Error);
                }
                budget -= 1;
                core::hint::spin_loop();
            }
            output(COM1, byte);
        }
        Ok(())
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
        // SAFETY: Ring zero, single bootstrap CPU; interrupts stay masked across halt and wakeup.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) }
    }
}
