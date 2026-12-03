use core::arch::asm;
use nova_abi::{
    ramfs::{MAX_NAME, valid_name},
    storage::listing::MAX_LIST_BYTES,
    user::{
        TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_CONTROL_VECTOR, TASK_DENIED,
        TASK_DIRECTORY_FULL, TASK_DISK_INVALID, TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE,
        TASK_FILE_MISSING, TASK_FILE_TOO_LONG, TASK_INVALID_FILE_NAME, TASK_LIST_FILES, TASK_OK,
        TASK_READ_FILE, TASK_WRITE_FILE,
    },
};

pub use nova_abi::storage::{files::MAX_FILE_TEXT, listing::Listing};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileError {
    InvalidName,
    NotFound,
    BufferTooSmall,
    DiskUnavailable,
    InvalidDisk,
    Device,
    Denied,
    InvalidRequest,
    DirectoryFull,
    TooLong,
    Unexpected(u64),
}

pub use FileError as ReadError;

/// Read one saved file into the caller's buffer and return its byte count.
/// The output is left alone on failure and bytes after the file are preserved.
pub fn read(name: &str, output: &mut [u8]) -> Result<usize, ReadError> {
    let mut packet = packet(name)?;
    let length = name.len();
    let capacity = output.len().min(MAX_FILE_TEXT);
    let received = transfer(TASK_READ_FILE, &mut packet, length, capacity)?;
    if received > capacity {
        return Err(FileError::InvalidRequest);
    }
    output[..received].copy_from_slice(&packet[length..length + received]);
    Ok(received)
}

/// Create or replace a saved text file. The shell must grant file write access
/// to this process when launching it. Text may contain printable ASCII and LF.
pub fn write(name: &str, text: &str) -> Result<(), FileError> {
    let mut packet = packet(name)?;
    if text.len() > MAX_FILE_TEXT {
        return Err(FileError::TooLong);
    }
    let length = name.len();
    packet[length..length + text.len()].copy_from_slice(text.as_bytes());
    transfer(TASK_WRITE_FILE, &mut packet, length, text.len()).map(|_| ())
}

/// Read a single snapshot of the saved-file directory.
pub fn list() -> Result<Listing, FileError> {
    let mut bytes = [0; MAX_LIST_BYTES];
    let length = transfer(TASK_LIST_FILES, &mut bytes, 0, MAX_LIST_BYTES)?;
    Listing::decode(bytes, length).ok_or(FileError::InvalidRequest)
}

fn packet(name: &str) -> Result<[u8; MAX_NAME + MAX_FILE_TEXT], FileError> {
    if !valid_name(name) {
        return Err(FileError::InvalidName);
    }
    let mut packet = [0; MAX_NAME + MAX_FILE_TEXT];
    packet[..name.len()].copy_from_slice(name.as_bytes());
    Ok(packet)
}

fn transfer(
    operation: u64,
    packet: &mut [u8],
    name_length: usize,
    text_length: usize,
) -> Result<usize, FileError> {
    let status: u64;
    let received: usize;
    // SAFETY: Callers supply a local stack packet, bound both lengths,
    // and retain exclusive access while the gate copies its bytes.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") packet.as_mut_ptr(),
            in("rsi") name_length,
            inlateout("rdx") text_length => received,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK => Ok(received),
        TASK_BAD_ARGUMENT => Err(FileError::InvalidRequest),
        TASK_INVALID_FILE_NAME => Err(FileError::InvalidName),
        TASK_FILE_MISSING => Err(FileError::NotFound),
        TASK_BUFFER_TOO_SMALL => Err(FileError::BufferTooSmall),
        TASK_DISK_UNAVAILABLE => Err(FileError::DiskUnavailable),
        TASK_DISK_INVALID => Err(FileError::InvalidDisk),
        TASK_DISK_IO_ERROR => Err(FileError::Device),
        TASK_DENIED => Err(FileError::Denied),
        TASK_DIRECTORY_FULL => Err(FileError::DirectoryFull),
        TASK_FILE_TOO_LONG => Err(FileError::TooLong),
        status => Err(FileError::Unexpected(status)),
    }
}
