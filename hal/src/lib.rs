#![no_std]
use core::{arch::asm, fmt};

pub mod x86;

fn output(port: u16, value: u8) {
    // SAFETY: The HAL calls this at ring zero with a port defined by the target PC.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags))
    }
}
fn line_status() -> u8 {
    let value;
    // SAFETY: COM1 line status is a readable byte port on the target machine.
    unsafe {
        asm!("in al, dx", in("dx") 0x3fdu16, out("al") value, options(nomem, nostack, preserves_flags))
    }
    value
}

pub struct Serial {
    _private: (),
}
impl Serial {
    /// # Safety
    /// Caller exclusively controls COM1 on the bootstrap CPU with interrupts disabled.
    pub unsafe fn init() -> Self {
        for (offset, value) in [(1, 0), (3, 0x80), (0, 1), (1, 0), (3, 3), (2, 0xc7), (4, 3)] {
            output(0x3f8 + offset, value);
        }
        Self { _private: () }
    }
}
impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            let mut budget = 100_000;
            while line_status() & 0x20 == 0 {
                if budget == 0 {
                    return Err(fmt::Error);
                }
                budget -= 1;
                core::hint::spin_loop();
            }
            output(0x3f8, byte);
        }
        Ok(())
    }
}
pub fn test_exit(value: u8) -> ! {
    output(0xf4, value);
    halt()
}
pub fn halt() -> ! {
    loop {
        // SAFETY: Ring zero, single bootstrap CPU; interrupts stay masked across halt and wakeup.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) }
    }
}
