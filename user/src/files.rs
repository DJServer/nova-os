use core::arch::asm;
use nova_abi::{
    ramfs::{MAX_NAME, valid_name},
    storage::listing::MAX_LIST_BYTES,
    user::{
        TASK_BAD_ARGUMENT, TASK_BUFFER_TOO_SMALL, TASK_CONTROL_VECTOR, TASK_DENIED,
        TASK_DIRECTORY_FULL, TASK_DISK_INVALID, TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE,
        TASK_FILE_EXISTS, TASK_FILE_MISSING, TASK_FILE_TOO_LONG, TASK_INVALID_FILE_NAME,
        TASK_INVALID_FILE_OFFSET, TASK_LIST_FILES, TASK_OK, TASK_READ_FILE, TASK_READ_FILE_AT,
        TASK_REMOVE_FILE, TASK_RENAME_FILE, TASK_WRITE_FILE, TASK_WRITE_FILE_AT,
    },
};

pub use nova_abi::storage::{
    files::{MAX_FILE_READ_CHUNK, MAX_FILE_TEXT, MAX_FILE_WRITE_CHUNK, MAX_SAVED_FILE_TEXT},
    listing::Listing,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileError {
    InvalidName,
    InvalidOffset,
    NotFound,
    AlreadyExists,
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
/// Files larger than the whole-file packet limit require read_at.
#[inline(never)]
pub fn read(name: &str, output: &mut [u8]) -> Result<usize, ReadError> {
    let mut packet = [0; MAX_NAME + MAX_FILE_TEXT];
    read_into(TASK_READ_FILE, name, 0, output, &mut packet)
}

/// Read up to one chunk at the given byte offset. A zero count marks EOF
/// or an empty destination. Unused output bytes are preserved.
pub fn read_at(name: &str, offset: u64, output: &mut [u8]) -> Result<usize, ReadError> {
    let mut packet = [0; MAX_NAME + MAX_FILE_READ_CHUNK];
    read_into(TASK_READ_FILE_AT, name, offset, output, &mut packet)
}

fn read_into(
    operation: u64,
    name: &str,
    offset: u64,
    output: &mut [u8],
    packet: &mut [u8],
) -> Result<usize, ReadError> {
    let length = put_name(packet, name)?;
    let capacity = output.len().min(packet.len() - MAX_NAME);
    let received = transfer(operation, packet, length, capacity, offset)?;
    if received > capacity {
        return Err(FileError::InvalidRequest);
    }
    output[..received].copy_from_slice(&packet[length..length + received]);
    Ok(received)
}

/// Create or replace a saved text file. The shell must grant file write access
/// to this process when launching it. Text may contain printable ASCII and LF.
/// To exceed the whole-file packet limit, create the file and extend it with write_at.
#[inline(never)]
pub fn write(name: &str, text: &str) -> Result<(), FileError> {
    if text.len() > MAX_FILE_TEXT {
        return Err(FileError::TooLong);
    }
    let mut packet = [0; MAX_NAME + MAX_FILE_TEXT];
    let length = put_name(&mut packet, name)?;
    packet[length..length + text.len()].copy_from_slice(text.as_bytes());
    transfer(TASK_WRITE_FILE, &mut packet, length, text.len(), 0).map(|_| ())
}

/// Overwrite a chunk in an existing saved file, or extend it from its current
/// end. This process needs a file write grant.
pub fn write_at(name: &str, offset: u64, text: &str) -> Result<(), FileError> {
    if text.len() > MAX_FILE_WRITE_CHUNK {
        return Err(FileError::TooLong);
    }
    let mut packet = [0; MAX_NAME + MAX_FILE_WRITE_CHUNK];
    let length = put_name(&mut packet, name)?;
    packet[length..length + text.len()].copy_from_slice(text.as_bytes());
    transfer(TASK_WRITE_FILE_AT, &mut packet, length, text.len(), offset).map(|_| ())
}

/// Remove a saved file. This process needs a file write grant.
pub fn remove(name: &str) -> Result<(), FileError> {
    let mut packet = [0; MAX_NAME];
    let length = put_name(&mut packet, name)?;
    transfer(TASK_REMOVE_FILE, &mut packet, length, 0, 0).map(|_| ())
}

/// Rename a saved file to an unused name. This process needs a file write grant.
pub fn rename(name: &str, replacement: &str) -> Result<(), FileError> {
    if !valid_name(replacement) {
        return Err(FileError::InvalidName);
    }
    let mut packet = [0; 2 * MAX_NAME];
    let length = put_name(&mut packet, name)?;
    packet[length..length + replacement.len()].copy_from_slice(replacement.as_bytes());
    transfer(TASK_RENAME_FILE, &mut packet, length, replacement.len(), 0).map(|_| ())
}

/// Read a single snapshot of the saved-file directory.
pub fn list() -> Result<Listing, FileError> {
    let mut bytes = [0; MAX_LIST_BYTES];
    let length = transfer(TASK_LIST_FILES, &mut bytes, 0, MAX_LIST_BYTES, 0)?;
    Listing::decode(bytes, length).ok_or(FileError::InvalidRequest)
}

fn put_name(packet: &mut [u8], name: &str) -> Result<usize, FileError> {
    if !valid_name(name) {
        return Err(FileError::InvalidName);
    }
    packet[..name.len()].copy_from_slice(name.as_bytes());
    Ok(name.len())
}

fn transfer(
    operation: u64,
    packet: &mut [u8],
    name_length: usize,
    text_length: usize,
    offset: u64,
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
            in("rcx") offset,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK => Ok(received),
        TASK_BAD_ARGUMENT => Err(FileError::InvalidRequest),
        TASK_INVALID_FILE_NAME => Err(FileError::InvalidName),
        TASK_INVALID_FILE_OFFSET => Err(FileError::InvalidOffset),
        TASK_FILE_MISSING => Err(FileError::NotFound),
        TASK_FILE_EXISTS => Err(FileError::AlreadyExists),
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
