use core::mem;

use nova_abi::{
    storage::{MAX_TEXT, RECORD_SECTORS, Sector, encode, header, latest, printable},
    user::{
        STORAGE_APPEND, STORAGE_BEGIN, STORAGE_BYTE, STORAGE_COMMIT, STORAGE_LOAD,
        TASK_BAD_ARGUMENT, TASK_DISK_EMPTY, TASK_DISK_INVALID, TASK_DISK_IO_ERROR,
        TASK_DISK_UNAVAILABLE, TASK_INVALID_OPERATION,
    },
};
use nova_hal::ata::{DataDisk, Error};

pub struct Storage {
    transfer: Transfer,
}

enum Transfer {
    Idle,
    Writing {
        bytes: [u8; MAX_TEXT],
        length: usize,
        written: usize,
    },
    Reading {
        bytes: [u8; MAX_TEXT],
        length: usize,
    },
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            transfer: Transfer::Idle,
        }
    }

    /// # Safety
    /// The BSP owns the data controller, with interrupts masked and no live child.
    pub unsafe fn call(&mut self, operation: u64, argument: u64) -> Result<u64, u64> {
        match operation {
            STORAGE_BEGIN => self.begin(argument),
            STORAGE_APPEND => self.append(argument),
            STORAGE_COMMIT => {
                let Transfer::Writing {
                    bytes,
                    length,
                    written,
                } = mem::replace(&mut self.transfer, Transfer::Idle)
                else {
                    return Err(TASK_BAD_ARGUMENT);
                };
                if written != length {
                    return Err(TASK_BAD_ARGUMENT);
                }
                // SAFETY: This call owns the controller for the whole commit.
                let (mut disk, sectors) = unsafe { open_catalog()? };
                let (sector, generation) = match latest(&sectors).map_err(|_| TASK_DISK_INVALID)? {
                    Some((slot, record)) => {
                        let next = record.generation.checked_add(1).ok_or(TASK_DISK_INVALID)?;
                        (RECORD_SECTORS[1 - slot], next)
                    }
                    None => (RECORD_SECTORS[0], 1),
                };
                let data = encode(generation, &bytes[..length]).map_err(|_| TASK_BAD_ARGUMENT)?;
                disk.write(sector, &data).map_err(disk_error)?;
                Ok(0)
            }
            STORAGE_LOAD => {
                self.transfer = Transfer::Idle;
                // SAFETY: This call owns the controller until both reads finish.
                let (_, sectors) = unsafe { open_catalog()? };
                let (_, record) = latest(&sectors)
                    .map_err(|_| TASK_DISK_INVALID)?
                    .ok_or(TASK_DISK_EMPTY)?;
                let length = record.text.len();
                let mut bytes = [0; MAX_TEXT];
                bytes[..length].copy_from_slice(record.text);
                self.transfer = Transfer::Reading { bytes, length };
                Ok(length as u64)
            }
            STORAGE_BYTE => {
                let Transfer::Reading { bytes, length } = &self.transfer else {
                    return Err(TASK_BAD_ARGUMENT);
                };
                let index = usize::try_from(argument).map_err(|_| TASK_BAD_ARGUMENT)?;
                bytes[..*length]
                    .get(index)
                    .copied()
                    .map(u64::from)
                    .ok_or(TASK_BAD_ARGUMENT)
            }
            _ => Err(TASK_INVALID_OPERATION),
        }
    }

    fn begin(&mut self, length: u64) -> Result<u64, u64> {
        self.transfer = Transfer::Idle;
        let length = usize::try_from(length).map_err(|_| TASK_BAD_ARGUMENT)?;
        if !(1..=MAX_TEXT).contains(&length) {
            return Err(TASK_BAD_ARGUMENT);
        }
        self.transfer = Transfer::Writing {
            bytes: [0; MAX_TEXT],
            length,
            written: 0,
        };
        Ok(0)
    }

    fn append(&mut self, byte: u64) -> Result<u64, u64> {
        let Transfer::Writing {
            bytes,
            length,
            written,
        } = &mut self.transfer
        else {
            return Err(TASK_BAD_ARGUMENT);
        };
        let byte = u8::try_from(byte).map_err(|_| TASK_BAD_ARGUMENT)?;
        if *written == *length || !printable(byte) {
            return Err(TASK_BAD_ARGUMENT);
        }
        bytes[*written] = byte;
        *written += 1;
        Ok(0)
    }
}

unsafe fn open_catalog() -> Result<(DataDisk, [Sector; 2]), u64> {
    // SAFETY: The caller holds exclusive controller ownership on the BSP.
    let mut disk = unsafe { DataDisk::open().map_err(disk_error)? };
    if disk.read(0).map_err(disk_error)? != header() {
        return Err(TASK_DISK_INVALID);
    }
    let first = disk.read(RECORD_SECTORS[0]).map_err(disk_error)?;
    let second = disk.read(RECORD_SECTORS[1]).map_err(disk_error)?;
    Ok((disk, [first, second]))
}

fn disk_error(error: Error) -> u64 {
    match error {
        Error::Absent => TASK_DISK_UNAVAILABLE,
        Error::Device | Error::Timeout => TASK_DISK_IO_ERROR,
    }
}
