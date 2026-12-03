use core::mem;

use nova_abi::{
    ramfs::{MAX_NAME, valid_name},
    storage::{
        MAX_TEXT, RECORD_SECTORS, SECTOR_BYTES, Sector, encode,
        files::{
            DIRECTORY_SECTORS, Directory, DirectorySlot, DirectorySnapshot, FileError,
            LEGACY_DIRECTORY_SECTORS, MAX_FILE_TEXT, latest_directory,
        },
        header, latest, printable,
    },
    user::{
        FILES_APPEND, FILES_BEGIN, FILES_LIST, FILES_NAME, FILES_READ, FILES_REMOVE, FILES_WRITE,
        STORAGE_APPEND, STORAGE_BEGIN, STORAGE_BYTE, STORAGE_COMMIT, STORAGE_LOAD,
        TASK_BAD_ARGUMENT, TASK_DIRECTORY_FULL, TASK_DISK_EMPTY, TASK_DISK_INVALID,
        TASK_DISK_IO_ERROR, TASK_DISK_UNAVAILABLE, TASK_FILE_EXISTS, TASK_FILE_MISSING,
        TASK_FILE_TOO_LONG, TASK_INVALID_FILE_NAME, TASK_INVALID_FILE_OFFSET,
        TASK_INVALID_OPERATION,
    },
};
use nova_hal::ata::{DataDisk, Error};

pub struct Storage {
    transfer: Transfer,
    directory: Directory,
    buffer: [u8; MAX_FILE_TEXT],
}

const MAX_STAGED: usize = MAX_NAME + MAX_TEXT + 1;
const _: () = assert!(MAX_STAGED <= MAX_FILE_TEXT);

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
            directory: Directory::new(),
            buffer: [0; MAX_FILE_TEXT],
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
                let (mut disk, sectors) = unsafe { open_pair(RECORD_SECTORS)? };
                let prior = latest(&sectors)
                    .map_err(|_| TASK_DISK_INVALID)?
                    .map(|(slot, record)| (slot, record.generation));
                let (sector, generation) = next_slot(RECORD_SECTORS, prior)?;
                let data = encode(generation, text).map_err(|_| TASK_BAD_ARGUMENT)?;
                disk.write(sector, &data).map_err(disk_error)?;
                Ok(0)
            }
            STORAGE_LOAD => {
                self.transfer = Transfer::Idle;
                // SAFETY: This call owns the controller until both reads finish.
                let (_, sectors) = unsafe { open_pair(RECORD_SECTORS)? };
                let (_, record) = latest(&sectors)
                    .map_err(|_| TASK_DISK_INVALID)?
                    .ok_or(TASK_DISK_EMPTY)?;
                Ok(self.stage_read(record.text))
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
        let (disk, prior, mut directory) = unsafe { open_directory()? };
        match operation {
            FILES_READ => {
                let file = directory.find(name).ok_or(TASK_FILE_MISSING)?;
                return Ok(self.stage_read(file.text()));
            }
            FILES_WRITE => directory.write(name, text).map_err(file_error)?,
            FILES_APPEND => directory.append(name, text).map_err(file_error)?,
            FILES_REMOVE => directory.remove(name).map_err(file_error)?,
            _ => unreachable!(),
        }
        commit_directory(disk, prior, &directory)?;
        Ok(0)
    }
}

/// # Safety
/// The BSP must have exclusive use of the initialized data controller.
pub unsafe fn read_directory() -> Result<Directory, u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    let (_, _, directory) = unsafe { open_directory()? };
    Ok(directory)
}

/// # Safety
/// The BSP must have exclusive use of the data controller with interrupts masked.
pub unsafe fn update_saved_directory(
    update: impl FnOnce(&mut Directory) -> Result<(), FileError>,
) -> Result<(), u64> {
    // SAFETY: The caller owns the controller with interrupts masked.
    let (disk, prior, mut directory) = unsafe { open_directory()? };
    update(&mut directory).map_err(file_error)?;
    commit_directory(disk, prior, &directory)
}

type Snapshot = Option<(DirectorySlot, u64)>;

/// # Safety
/// The BSP must own the data controller with interrupts masked.
unsafe fn open_directory() -> Result<(DataDisk, Snapshot, Directory), u64> {
    // SAFETY: The caller owns the controller.
    let mut disk = unsafe { open_data_disk()? };
    let mut legacy = [[0; SECTOR_BYTES]; 2];
    for (sector, bytes) in LEGACY_DIRECTORY_SECTORS.into_iter().zip(&mut legacy) {
        *bytes = disk.read(sector).map_err(disk_error)?;
    }
    let mut wide: [DirectorySnapshot; 2] =
        [[[0; SECTOR_BYTES]; nova_abi::storage::files::DIRECTORY_SLOT_SECTORS]; 2];
    for (sectors, slot) in DIRECTORY_SECTORS.into_iter().zip(&mut wide) {
        for (sector, bytes) in sectors.into_iter().zip(slot) {
            *bytes = disk.read(sector).map_err(disk_error)?;
        }
    }
    let (prior, directory) =
        match latest_directory(&legacy, &wide).map_err(|_| TASK_DISK_INVALID)? {
            Some((slot, generation, directory)) => (Some((slot, generation)), directory),
            None => (None, Directory::default()),
        };
    Ok((disk, prior, directory))
}

fn commit_directory(mut disk: DataDisk, prior: Snapshot, directory: &Directory) -> Result<(), u64> {
    let (slot, generation) = match prior {
        Some((slot, generation)) => {
            let next = generation.checked_add(1).ok_or(TASK_DISK_INVALID)?;
            let slot = match slot {
                DirectorySlot::Wide(index) => 1 - index,
                DirectorySlot::Legacy(_) => 0,
            };
            (slot, next)
        }
        None => (0, 1),
    };
    let sectors = DIRECTORY_SECTORS[slot];
    let data = directory
        .encode(generation)
        .map_err(|_| TASK_DISK_INVALID)?;

    // Invalidate the destination, then flush its payload before publishing its header.
    // The other slot (or the untouched legacy record during migration) stays readable.
    disk.write(sectors[0], &[0; SECTOR_BYTES])
        .map_err(disk_error)?;
    for (&sector, bytes) in sectors[1..].iter().zip(&data[1..]) {
        disk.write(sector, bytes).map_err(disk_error)?;
    }
    disk.write(sectors[0], &data[0]).map_err(disk_error)
}

fn next_slot(sectors: [u32; 2], prior: Option<(usize, u64)>) -> Result<(u32, u64), u64> {
    match prior {
        Some((slot, generation)) => {
            let next = generation.checked_add(1).ok_or(TASK_DISK_INVALID)?;
            Ok((sectors[1 - slot], next))
        }
        None => Ok((sectors[0], 1)),
    }
}

unsafe fn open_pair(sectors: [u32; 2]) -> Result<(DataDisk, [Sector; 2]), u64> {
    // SAFETY: The caller holds exclusive controller ownership on the BSP.
    let mut disk = unsafe { open_data_disk()? };
    let first = disk.read(sectors[0]).map_err(disk_error)?;
    let second = disk.read(sectors[1]).map_err(disk_error)?;
    Ok((disk, [first, second]))
}

unsafe fn open_data_disk() -> Result<DataDisk, u64> {
    // SAFETY: The caller holds exclusive controller ownership on the BSP.
    let mut disk = unsafe { DataDisk::open().map_err(disk_error)? };
    if disk.read(0).map_err(disk_error)? != header() {
        return Err(TASK_DISK_INVALID);
    }
    Ok(disk)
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

fn disk_error(error: Error) -> u64 {
    match error {
        Error::Absent => TASK_DISK_UNAVAILABLE,
        Error::Device | Error::Timeout => TASK_DISK_IO_ERROR,
    }
}
