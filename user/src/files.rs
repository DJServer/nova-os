use core::arch::asm;
use nova_abi::{
    ramfs::{MAX_NAME, valid_name},
    user::{
        TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_CONTROL_VECTOR, TASK_DENIED,
        TASK_DISK_INVALID, TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE, TASK_FILE_MISSING,
        TASK_INVALID_FILE_NAME, TASK_OK, TASK_READ_FILE,
    },
};

pub use nova_abi::storage::files::MAX_FILE_TEXT;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadError {
    InvalidName,
    NotFound,
    BufferTooSmall,
    DiskUnavailable,
    InvalidDisk,
    Device,
    Denied,
    InvalidRequest,
    Unexpected(u64),
}

/// Read one saved file into the caller's buffer and return its byte count.
/// The output is left alone on failure and bytes after the file are preserved.
pub fn read(name: &str, output: &mut [u8]) -> Result<usize, ReadError> {
    if !valid_name(name) {
        return Err(ReadError::InvalidName);
    }
    let mut packet = [0; MAX_NAME + MAX_FILE_TEXT];
    let length = name.len();
    let capacity = output.len().min(MAX_FILE_TEXT);
    packet[..length].copy_from_slice(name.as_bytes());
    let status: u64;
    let received: usize;
    // SAFETY: The packet is initialized and lives on this task's stack.
    // The gate may read its name and write only within its advertised space.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_READ_FILE => status,
            in("rdi") packet.as_mut_ptr(),
            in("rsi") length,
            inlateout("rdx") capacity => received,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK if received <= capacity => {
            output[..received].copy_from_slice(&packet[length..length + received]);
            Ok(received)
        }
        TASK_OK | TASK_BAD_ARGUMENT => Err(ReadError::InvalidRequest),
        TASK_INVALID_FILE_NAME => Err(ReadError::InvalidName),
        TASK_FILE_MISSING => Err(ReadError::NotFound),
        TASK_BUFFER_TOO_SMALL => Err(ReadError::BufferTooSmall),
        TASK_DISK_UNAVAILABLE => Err(ReadError::DiskUnavailable),
        TASK_DISK_INVALID => Err(ReadError::InvalidDisk),
        TASK_DISK_IO_ERROR => Err(ReadError::Device),
        TASK_DENIED => Err(ReadError::Denied),
        status => Err(ReadError::Unexpected(status)),
    }
}
