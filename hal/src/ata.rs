use core::arch::asm;

use nova_abi::storage::{SECTOR_BYTES, Sector};

use crate::{input, output};

const DATA: u16 = 0x170;
const SECTOR_COUNT: u16 = DATA + 2;
const LBA_LOW: u16 = DATA + 3;
const DRIVE: u16 = DATA + 6;
const COMMAND: u16 = DATA + 7;
const CONTROL: u16 = 0x376;
const BUSY: u8 = 0x80;
const READY: u8 = 0x40;
const FAULT: u8 = 0x20;
const REQUEST: u8 = 0x08;
const ERROR: u8 = 0x01;
const DISABLE_INTERRUPT: u8 = 0x02;
const MASTER_LBA: u8 = 0xe0;
const READ_SECTOR: u8 = 0x20;
const WRITE_SECTOR: u8 = 0x30;
const FLUSH_CACHE: u8 = 0xe7;
const POLL_LIMIT: usize = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Absent,
    Device,
    Timeout,
}

pub struct DataDisk {
    _exclusive: (),
}

impl DataDisk {
    /// Open the master device on the QEMU data controller.
    ///
    /// # Safety
    /// The BSP must have exclusive use of the fixed ATA ports, with interrupts
    /// masked. No other controller instance may remain live.
    pub unsafe fn open() -> Result<Self, Error> {
        output(CONTROL, DISABLE_INTERRUPT);
        output(DRIVE, MASTER_LBA);
        settle();
        wait(READY, false)?;
        Ok(Self { _exclusive: () })
    }

    pub fn read(&mut self, sector: u32) -> Result<Sector, Error> {
        self.transfer(sector, READ_SECTOR)?;
        let mut result = [0; SECTOR_BYTES];
        for bytes in result.as_chunks_mut::<2>().0 {
            let word: u16;
            // SAFETY: The exclusive controller has a single read sector ready.
            unsafe {
                asm!("in ax, dx", in("dx") DATA, out("ax") word,
                    options(nomem, nostack, preserves_flags));
            }
            *bytes = word.to_le_bytes();
        }
        settle();
        wait(READY, true)?;
        Ok(result)
    }

    pub fn write(&mut self, sector: u32, data: &Sector) -> Result<(), Error> {
        self.transfer(sector, WRITE_SECTOR)?;
        for &bytes in data.as_chunks::<2>().0 {
            let word = u16::from_le_bytes(bytes);
            // SAFETY: The exclusive controller has requested one write sector.
            unsafe {
                asm!("out dx, ax", in("dx") DATA, in("ax") word,
                    options(nomem, nostack, preserves_flags));
            }
        }
        settle();
        wait(READY, true)?;
        output(COMMAND, FLUSH_CACHE);
        settle();
        wait(READY, true)
    }

    fn transfer(&mut self, sector: u32, command: u8) -> Result<(), Error> {
        if sector > 0x0fff_ffff {
            return Err(Error::Device);
        }
        wait(READY, false)?;
        output(DRIVE, MASTER_LBA | ((sector >> 24) as u8));
        settle();
        wait(READY, false)?;
        output(SECTOR_COUNT, 1);
        for (index, byte) in sector.to_le_bytes()[..3].iter().enumerate() {
            output(LBA_LOW + index as u16, *byte);
        }
        output(COMMAND, command);
        settle();
        wait(READY | REQUEST, true)
    }
}

fn settle() {
    for _ in 0..4 {
        input(CONTROL);
    }
}

fn wait(expected: u8, check_error: bool) -> Result<(), Error> {
    for _ in 0..POLL_LIMIT {
        let status = input(CONTROL);
        if status == 0 || status == 0xff {
            return Err(Error::Absent);
        }
        if status & BUSY == 0 {
            if check_error && status & (ERROR | FAULT) != 0 {
                return Err(Error::Device);
            }
            if status & (READY | REQUEST) == expected {
                return Ok(());
            }
        }
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}
