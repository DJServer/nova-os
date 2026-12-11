use core::{arch::asm, fmt};
use nova_abi::{
    ipc::{DENIED, OK},
    user::{
        CONSOLE_INVALID_BYTE, CONSOLE_IO_ERROR, CONSOLE_WRITE_MAX, CONSOLE_WRITE_VECTOR,
        TASK_CONSOLE_ERROR, TASK_CONSOLE_INVALID_BYTE, TASK_CONSOLE_WRITE, TASK_CONTROL_VECTOR,
        TASK_OK,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Denied,
    InvalidByte,
    Device,
    Unknown(u64),
}

/// Write text through the task's console. Each piece of up to
/// `CONSOLE_WRITE_MAX` bytes reaches the console in one call, so kernel
/// reports and other tasks cannot split it, and a piece with a byte the
/// console rejects prints nothing. Where the call is unavailable, as on an
/// application processor or for a task whose stack lies outside the task
/// stack page, the text goes byte by byte. On error, earlier
/// pieces, or earlier bytes in that case, may already have reached the
/// console.
pub fn write(text: &str) -> Result<(), Error> {
    for piece in text.as_bytes().chunks(CONSOLE_WRITE_MAX) {
        // The kernel reads the text from this task's stack.
        let mut staged = [0; CONSOLE_WRITE_MAX];
        let staged = &mut staged[..piece.len()];
        staged.copy_from_slice(piece);
        match write_whole(staged) {
            TASK_OK => {}
            TASK_CONSOLE_INVALID_BYTE => return Err(Error::InvalidByte),
            TASK_CONSOLE_ERROR => return Err(Error::Device),
            // Denied, unknown or a stack outside the task stack page: this
            // task cannot use the call here.
            _ => write_bytes(staged)?,
        }
    }
    Ok(())
}

/// Write `bytes`, which live on this task's stack, in one call and return
/// the kernel's status. Nothing was printed unless it is `TASK_OK`.
fn write_whole(bytes: &[u8]) -> u64 {
    let status: u64;
    // SAFETY: Task control takes the operation in RAX and the stack address
    // and length in RDI and RSI. It only reads the bytes, returns the status
    // in RAX and the count in RDX, and preserves the other registers.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_CONSOLE_WRITE => status,
            in("rdi") bytes.as_ptr().addr() as u64,
            in("rsi") bytes.len() as u64,
            lateout("rdx") _,
            options(nostack, preserves_flags, readonly),
        );
    }
    status
}

fn write_bytes(bytes: &[u8]) -> Result<(), Error> {
    for &byte in bytes {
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

/// Move up to `bytes.len()` bytes of this task's standard input into
/// `bytes`, waiting until there are some, and return the count; zero means
/// the input has ended. Only a program the desktop Terminal runs has a
/// standard input: the line its user typed, ending in a newline. See
/// docs/adr/kernel-terminal-input.md.
pub fn read(bytes: &mut [u8]) -> Result<usize, Error> {
    let status: u64;
    let count: u64;
    // SAFETY: Task control takes the operation in RAX and the destination and
    // capacity in RDI and RSI. The kernel writes at most the capacity there,
    // returns the status in RAX and the count in RDX, and preserves the
    // other registers.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") nova_abi::user::TASK_READ_INPUT => status,
            in("rdi") bytes.as_mut_ptr().addr() as u64,
            in("rsi") bytes.len() as u64,
            lateout("rdx") count,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK => Ok(count as usize),
        nova_abi::user::TASK_DENIED => Err(Error::Denied),
        status => Err(Error::Unknown(status)),
    }
}

pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        write(text).map_err(|_| fmt::Error)
    }

    /// Format the whole message first, so `writeln!` prints one piece.
    fn write_fmt(&mut self, arguments: fmt::Arguments<'_>) -> fmt::Result {
        let mut line = Line::default();
        fmt::write(&mut line, arguments)?;
        line.flush()
    }
}

/// Formatted text waiting for the console. It flushes whenever it fills.
struct Line {
    bytes: [u8; CONSOLE_WRITE_MAX],
    length: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            bytes: [0; CONSOLE_WRITE_MAX],
            length: 0,
        }
    }
}

impl Line {
    fn flush(&mut self) -> fmt::Result {
        let length = core::mem::take(&mut self.length);
        let text = core::str::from_utf8(&self.bytes[..length]).map_err(|_| fmt::Error)?;
        write(text).map_err(|_| fmt::Error)
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for &byte in text.as_bytes() {
            if self.length == CONSOLE_WRITE_MAX {
                self.flush()?;
            }
            self.bytes[self.length] = byte;
            self.length += 1;
        }
        Ok(())
    }
}
