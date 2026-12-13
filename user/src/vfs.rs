use core::arch::asm;
use nova_abi::user::*;

pub use nova_abi::vfs::{MAX_NAME, MAX_PATH, MAX_READ, MAX_WRITE, READ, TRAVERSE, WRITE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    NotFound,
    NotDirectory,
    IsDirectory,
    Denied,
    ReadOnly,
    BadHandle,
    HandlesFull,
    BufferTooSmall,
    Device,
    InvalidDisk,
    InvalidOffset,
    Exists,
    NotEmpty,
    Full,
    TooLong,
    CrossMount,
    Busy,
    /// The owner's disk quota is used up (ADR 0129).
    OverQuota,
    Unexpected(u64),
}

/// An open VFS file or directory belonging to this task. Dropping it closes it.
/// The kernel also closes all handles on task retirement.
#[derive(Debug)]
pub struct Handle(u64);

impl Handle {
    pub fn open(path: &str, rights: u64) -> Result<Self, Error> {
        path_call(TASK_VFS_OPEN, path, rights).map(Self)
    }

    /// Read at the current offset. Zero indicates EOF or an empty output buffer.
    /// The kernel copies straight into `output`, which may live anywhere
    /// in this task's memory.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, Error> {
        let capacity = output.len().min(MAX_READ);
        counted(
            call(TASK_VFS_READ, &mut output[..capacity], self.0)?,
            capacity,
        )
    }

    /// Get the next basename. EOF returns None. Short buffers preserve the cursor.
    pub fn next<'a>(&mut self, output: &'a mut [u8]) -> Result<Option<&'a str>, Error> {
        let capacity = output.len().min(MAX_NAME);
        let count = counted(
            call(TASK_VFS_NEXT, &mut output[..capacity], self.0)?,
            capacity,
        )?;
        if count == 0 {
            return Ok(None);
        }
        core::str::from_utf8(&output[..count])
            .map(Some)
            .map_err(|_| Error::InvalidPath)
    }

    /// Commit up to MAX_WRITE bytes at the current cursor.
    pub fn write(&mut self, input: &[u8]) -> Result<usize, Error> {
        let count = input.len().min(MAX_WRITE);
        // The kernel only reads the bytes of a write.
        counted(
            invoke(TASK_VFS_WRITE, input.as_ptr() as u64, count, self.0)?,
            count,
        )
    }

    /// Read into an arbitrary address, for the probe of the kernel's buffer
    /// checks. The kernel refuses ranges this task could not store to.
    #[cfg(feature = "desktop-fault-probe")]
    pub fn read_raw(&mut self, address: u64, length: usize) -> Result<usize, Error> {
        counted(invoke(TASK_VFS_READ, address, length, self.0)?, length)
    }

    pub fn seek(&mut self, offset: u64) -> Result<u64, Error> {
        invoke(TASK_VFS_SEEK, offset, 0, self.0)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = call(TASK_VFS_CLOSE, &mut [], self.0);
    }
}

/// Accept a kernel byte count only within the packet it described.
fn counted(count: u64, capacity: usize) -> Result<usize, Error> {
    usize::try_from(count)
        .ok()
        .filter(|&count| count <= capacity)
        .ok_or(Error::Unexpected(count))
}

fn call(operation: u64, packet: &mut [u8], value: u64) -> Result<u64, Error> {
    invoke(operation, packet.as_mut_ptr() as u64, packet.len(), value)
}

pub fn create_file(path: &str) -> Result<(), Error> {
    path_call(TASK_VFS_CREATE, path, TASK_VFS_CREATE_FILE).map(|_| ())
}

pub fn create_directory(path: &str) -> Result<(), Error> {
    path_call(TASK_VFS_CREATE, path, TASK_VFS_CREATE_DIRECTORY).map(|_| ())
}

/// Manager leader only. Advance tenant removal or release a reviewed quota.
pub fn cleanup_step(path: &str, owner: u64) -> Result<u64, Error> {
    if owner == 0 {
        return Err(Error::Denied);
    }
    path_call(TASK_VFS_REMOVE, path, owner)
}

pub fn remove(path: &str) -> Result<(), Error> {
    path_call(TASK_VFS_REMOVE, path, 0).map(|_| ())
}

pub fn rename(source: &str, target: &str) -> Result<(), Error> {
    if source.len() > MAX_PATH || target.len() > MAX_PATH {
        return Err(Error::InvalidPath);
    }
    let mut packet = [0; 2 * MAX_PATH];
    packet[..source.len()].copy_from_slice(source.as_bytes());
    packet[source.len()..source.len() + target.len()].copy_from_slice(target.as_bytes());
    invoke(
        TASK_VFS_RENAME,
        packet.as_mut_ptr() as u64,
        source.len(),
        target.len() as u64,
    )
    .map(|_| ())
}

fn path_call(operation: u64, path: &str, value: u64) -> Result<u64, Error> {
    if path.len() > MAX_PATH {
        return Err(Error::InvalidPath);
    }
    // The kernel only reads a path.
    invoke(operation, path.as_ptr() as u64, path.len(), value)
}

fn invoke(operation: u64, address: u64, length: usize, value: u64) -> Result<u64, Error> {
    let status: u64;
    let result: u64;
    // SAFETY: Packet operations borrow the caller's buffer until the gate
    // returns, and the kernel writes only to buffers passed as mutable. Seek
    // and close pass scalar arguments.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") address,
            in("rsi") length,
            inlateout("rdx") value => result,
            options(nostack, preserves_flags),
        );
    }
    match status {
        TASK_OK => Ok(result),
        TASK_INVALID_FILE_NAME => Err(Error::InvalidPath),
        TASK_NOT_FOUND => Err(Error::NotFound),
        TASK_VFS_NOT_DIRECTORY => Err(Error::NotDirectory),
        TASK_VFS_IS_DIRECTORY => Err(Error::IsDirectory),
        TASK_DENIED => Err(Error::Denied),
        TASK_VFS_READ_ONLY => Err(Error::ReadOnly),
        TASK_VFS_BAD_HANDLE => Err(Error::BadHandle),
        TASK_VFS_HANDLES_FULL => Err(Error::HandlesFull),
        TASK_BUFFER_TOO_SMALL => Err(Error::BufferTooSmall),
        TASK_DISK_IO_ERROR => Err(Error::Device),
        TASK_DISK_INVALID => Err(Error::InvalidDisk),
        TASK_INVALID_FILE_OFFSET => Err(Error::InvalidOffset),
        TASK_FILE_EXISTS => Err(Error::Exists),
        TASK_VFS_NOT_EMPTY => Err(Error::NotEmpty),
        TASK_DIRECTORY_FULL => Err(Error::Full),
        TASK_FILE_TOO_LONG => Err(Error::TooLong),
        TASK_VFS_CROSS_MOUNT => Err(Error::CrossMount),
        TASK_BUSY => Err(Error::Busy),
        TASK_OVER_LIMIT => Err(Error::OverQuota),
        status => Err(Error::Unexpected(status)),
    }
}
