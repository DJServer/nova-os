use core::mem;

use nova_abi::{
    elf::UserElf,
    package::Package,
    ramfs::{MAX_NAME, valid_name},
    storage::{
        MAX_TEXT,
        binary::{BinaryInfo, MAX_BINARY_BYTES},
        block::Error as BlockError,
        files::{FileError, MAX_SAVED_FILE_TEXT, SavedDirectory},
        printable,
        volume::{Error, Volume},
    },
    user::{
        FILES_APPEND, FILES_BEGIN, FILES_LIST, FILES_NAME, FILES_READ, FILES_REMOVE, FILES_WRITE,
        STORAGE_APPEND, STORAGE_BEGIN, STORAGE_BYTE, STORAGE_COMMIT, STORAGE_LOAD,
        TASK_BAD_ARGUMENT, TASK_DIRECTORY_FULL, TASK_DISK_EMPTY, TASK_DISK_INVALID,
        TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE, TASK_FILE_EXISTS, TASK_FILE_MISSING,
        TASK_FILE_TOO_LONG, TASK_INVALID_EXECUTABLE, TASK_INVALID_FILE_NAME,
        TASK_INVALID_FILE_OFFSET, TASK_INVALID_OPERATION,
    },
};
use nova_hal::ata::DataDisk;

pub struct Storage {
    transfer: Transfer,
    directory: SavedDirectory,
    buffer: [u8; MAX_SAVED_FILE_TEXT],
}

const MAX_STAGED: usize = MAX_NAME + MAX_TEXT + 1;
const _: () = assert!(MAX_STAGED <= MAX_SAVED_FILE_TEXT);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Staging {
    Note,
    File,
}

enum Transfer {
    Idle,
    Writing {
        length: usize,
        written: usize,
        kind: Staging,
    },
    Reading {
        length: usize,
    },
    Listing,
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            transfer: Transfer::Idle,
            directory: SavedDirectory::new(),
            buffer: [0; MAX_SAVED_FILE_TEXT],
        }
    }

    /// # Safety
    /// The BSP owns the data controller, with interrupts masked and no live child.
    pub unsafe fn call(&mut self, operation: u64, argument: u64) -> Result<u64, u64> {
        match operation {
            STORAGE_BEGIN => self.begin(argument, Staging::Note),
            FILES_BEGIN => self.begin(argument, Staging::File),
            STORAGE_APPEND => self.append(argument),
            STORAGE_COMMIT => {
                let text = self.take_stage(Staging::Note)?;
                // SAFETY: This call owns the controller for the whole commit.
                unsafe { open_volume()? }
                    .write_note(text)
                    .map_err(volume_error)?;
                Ok(0)
            }
            STORAGE_LOAD => {
                self.transfer = Transfer::Idle;
                let mut note = [0; MAX_TEXT];
                // SAFETY: This call owns the controller until both reads finish.
                let text = unsafe { open_volume()? }
                    .read_note(&mut note)
                    .map_err(volume_error)?;
                Ok(self.stage_read(text))
            }
            STORAGE_BYTE => {
                let Transfer::Reading { length } = self.transfer else {
                    return Err(TASK_BAD_ARGUMENT);
                };
                let index = usize::try_from(argument).map_err(|_| TASK_BAD_ARGUMENT)?;
                self.buffer[..length]
                    .get(index)
                    .copied()
                    .map(u64::from)
                    .ok_or(TASK_BAD_ARGUMENT)
            }
            FILES_LIST => {
                self.transfer = Transfer::Idle;
                // SAFETY: The caller granted this operation exclusive disk access.
                let directory = unsafe { read_directory()? };
                let count = directory.count();
                self.directory = directory;
                self.transfer = Transfer::Listing;
                Ok(count as u64)
            }
            FILES_NAME => {
                if !matches!(self.transfer, Transfer::Listing) {
                    return Err(TASK_BAD_ARGUMENT);
                }
                let index = usize::try_from(argument >> 8).map_err(|_| TASK_BAD_ARGUMENT)?;
                let file = self.directory.file(index).ok_or(TASK_FILE_MISSING)?;
                let byte = file.name().as_bytes().get((argument & 0xff) as usize);
                Ok(byte.copied().map_or(0, u64::from))
            }
            FILES_WRITE | FILES_READ | FILES_REMOVE | FILES_APPEND => {
                // SAFETY: The caller granted this operation exclusive disk access.
                unsafe { self.file_operation(operation) }
            }
            _ => Err(TASK_INVALID_OPERATION),
        }
    }

    fn begin(&mut self, length: u64, kind: Staging) -> Result<u64, u64> {
        self.transfer = Transfer::Idle;
        let length = usize::try_from(length).map_err(|_| TASK_BAD_ARGUMENT)?;
        let limit = match kind {
            Staging::Note => MAX_TEXT,
            Staging::File => MAX_STAGED,
        };
        if !(1..=limit).contains(&length) {
            return Err(TASK_BAD_ARGUMENT);
        }
        self.transfer = Transfer::Writing {
            length,
            written: 0,
            kind,
        };
        Ok(0)
    }

    fn append(&mut self, byte: u64) -> Result<u64, u64> {
        let Transfer::Writing {
            length, written, ..
        } = &mut self.transfer
        else {
            return Err(TASK_BAD_ARGUMENT);
        };
        let byte = u8::try_from(byte).map_err(|_| TASK_BAD_ARGUMENT)?;
        if *written == *length || !printable(byte) {
            return Err(TASK_BAD_ARGUMENT);
        }
        self.buffer[*written] = byte;
        *written += 1;
        Ok(0)
    }

    fn take_stage(&mut self, expected: Staging) -> Result<&[u8], u64> {
        match mem::replace(&mut self.transfer, Transfer::Idle) {
            Transfer::Writing {
                length,
                written,
                kind,
            } if written == length && kind == expected => Ok(&self.buffer[..length]),
            _ => Err(TASK_BAD_ARGUMENT),
        }
    }

    fn stage_read(&mut self, text: &[u8]) -> u64 {
        let length = text.len();
        self.buffer[..length].copy_from_slice(text);
        self.transfer = Transfer::Reading { length };
        length as u64
    }

    unsafe fn file_operation(&mut self, operation: u64) -> Result<u64, u64> {
        let input = self.take_stage(Staging::File)?;
        let (name, text) = if matches!(operation, FILES_WRITE | FILES_APPEND) {
            let split = input
                .iter()
                .position(|byte| *byte == b' ')
                .ok_or(TASK_BAD_ARGUMENT)?;
            let (name, text) = input.split_at(split);
            let text = text.trim_ascii_start();
            if !(1..=MAX_TEXT).contains(&text.len()) {
                return Err(TASK_BAD_ARGUMENT);
            }
            (name, text)
        } else {
            (input, &[][..])
        };
        let name = core::str::from_utf8(name)
            .ok()
            .filter(|name| valid_name(name))
            .ok_or(TASK_INVALID_FILE_NAME)?;
        // SAFETY: The caller granted this operation exclusive disk access.
        let mut volume = unsafe { open_volume()? };
        if operation == FILES_READ {
            let directory = volume.read_directory().map_err(volume_error)?;
            let file = directory.find(name).ok_or(TASK_FILE_MISSING)?;
            return Ok(self.stage_read(file.text()));
        }
        volume
            .update_directory(|directory| match operation {
                FILES_WRITE => directory.write(name, text),
                FILES_APPEND => directory.append(name, text),
                FILES_REMOVE => directory.remove(name),
                _ => unreachable!(),
            })
            .map_err(volume_error)?;
        Ok(0)
    }
}

/// # Safety
/// The BSP must have exclusive use of the initialized data controller.
pub unsafe fn read_directory() -> Result<SavedDirectory, u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    unsafe { open_volume()? }
        .read_directory()
        .map_err(volume_error)
}

/// # Safety
/// The BSP must have exclusive use of the data controller with interrupts masked.
pub unsafe fn update_saved_directory(
    update: impl FnOnce(&mut SavedDirectory) -> Result<(), FileError>,
) -> Result<(), u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    unsafe { open_volume()? }
        .update_directory(update)
        .map_err(volume_error)
}

/// # Safety
/// The BSP must own the data controller with interrupts masked.
pub unsafe fn verify_binary(name: &str) -> Result<BinaryInfo, u64> {
    // SAFETY: The caller has exclusive controller access for the verification.
    let mut volume = unsafe { open_volume()? };
    volume
        .open_binary(name)
        .map(|file| file.info())
        .map_err(volume_error)
}

// The BSP fills this scratch only during a synchronous disk launch. The
// callback copies segment data into task frames before returning.
static mut DISK_EXECUTABLE: [u8; MAX_BINARY_BYTES] = [0; MAX_BINARY_BYTES];

/// # Safety
/// The BSP has exclusive controller access, interrupts are masked and no
/// other disk launch can use the scratch buffer during the callback.
pub unsafe fn with_binary_executable<T>(
    name: &str,
    launch: impl FnOnce(UserElf<'_>) -> Result<T, u64>,
) -> Result<T, u64> {
    let packaged = if name.ends_with(".npkg") {
        true
    } else if name.ends_with(".elf") {
        false
    } else {
        return Err(TASK_INVALID_EXECUTABLE);
    };
    // SAFETY: The caller owns the controller for the whole transfer.
    let mut volume = unsafe { open_volume()? };
    let mut file = volume.open_binary(name).map_err(volume_error)?;
    let scratch = &raw mut DISK_EXECUTABLE;
    // SAFETY: The caller holds sole access to the mapped scratch buffer. The
    // verified binary format bounds the length to the capacity of the buffer.
    let bytes = unsafe { &mut *scratch }
        .get_mut(..file.info().bytes)
        .ok_or(TASK_DISK_INVALID)?;
    if file.read_at(0, bytes).map_err(|_| TASK_DISK_IO_ERROR)? != bytes.len() {
        return Err(TASK_DISK_IO_ERROR);
    }
    let executable = if packaged {
        Package::parse(bytes)
            .map_err(|_| TASK_INVALID_EXECUTABLE)?
            .executable()
    } else {
        bytes
    };
    let elf = UserElf::parse(executable).map_err(|_| TASK_INVALID_EXECUTABLE)?;
    if elf.heap_base().is_none() {
        return Err(TASK_INVALID_EXECUTABLE);
    }
    launch(elf)
}

unsafe fn open_volume() -> Result<Volume<DataDisk>, u64> {
    // SAFETY: The caller holds exclusive controller ownership on the BSP.
    let disk = unsafe { DataDisk::open() }.map_err(|error| volume_error(error.into()))?;
    Volume::open(disk).map_err(volume_error)
}

fn file_error(error: FileError) -> u64 {
    match error {
        FileError::Full => TASK_DIRECTORY_FULL,
        FileError::Missing => TASK_FILE_MISSING,
        FileError::Exists => TASK_FILE_EXISTS,
        FileError::InvalidOffset => TASK_INVALID_FILE_OFFSET,
        FileError::InvalidName => TASK_INVALID_FILE_NAME,
        FileError::InvalidText => TASK_BAD_ARGUMENT,
        FileError::TooLong => TASK_FILE_TOO_LONG,
    }
}

fn volume_error(error: Error) -> u64 {
    match error {
        Error::Block(BlockError::Absent) => TASK_DISK_UNAVAILABLE,
        Error::Block(BlockError::Device | BlockError::Timeout) => TASK_DISK_IO_ERROR,
        Error::Invalid => TASK_DISK_INVALID,
        Error::Empty => TASK_DISK_EMPTY,
        Error::InvalidNote => TASK_BAD_ARGUMENT,
        Error::File(error) => file_error(error),
    }
}
