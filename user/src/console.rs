use core::{arch::asm, fmt};
use nova_abi::{
    ipc::{DENIED, OK},
    user::{CONSOLE_INVALID_BYTE, CONSOLE_IO_ERROR, CONSOLE_WRITE_VECTOR},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Denied,
    InvalidByte,
    Device,
    Unknown(u64),
}

/// Write text through the task's console gate. On error, earlier bytes may
/// already have reached the console.
pub fn write(text: &str) -> Result<(), Error> {
    for byte in text.bytes() {
        let status: u64;
        // SAFETY: The console gate accepts a byte and returns its result in RAX.
        unsafe {
            asm!(
                "int {vector}",
                vector = const CONSOLE_WRITE_VECTOR,
                in("rdi") u64::from(byte),
                lateout("rax") status,
                options(nostack, preserves_flags),
            );
        }
        match status {
            OK => {}
            DENIED => return Err(Error::Denied),
            CONSOLE_INVALID_BYTE => return Err(Error::InvalidByte),
            CONSOLE_IO_ERROR => return Err(Error::Device),
            status => return Err(Error::Unknown(status)),
        }
    }
    Ok(())
}

pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        write(text).map_err(|_| fmt::Error)
    }
}
