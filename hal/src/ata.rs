use core::arch::asm;

use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error},
};

use crate::{input, output};

const SECTOR_COUNT: u16 = 2;
const LBA_LOW: u16 = 3;
const DRIVE: u16 = 6;
const COMMAND: u16 = 7;
const BUSY: u8 = 0x80;
const READY: u8 = 0x40;
const FAULT: u8 = 0x20;
const REQUEST: u8 = 0x08;
const ERROR: u8 = 0x01;
const DISABLE_INTERRUPT: u8 = 0x02;
const MASTER_LBA: u8 = 0xe0;
const READ_SECTOR: u8 = 0x20;
const WRITE_SECTOR: u8 = 0x30;
const IDENTIFY: u8 = 0xec;
const FLUSH_CACHE: u8 = 0xe7;
const LBA28_SECTORS: u64 = 1 << 28;
const POLL_LIMIT: usize = 300_000;

pub struct DataDisk {
    base: u16,
    control: u16,
}

impl DataDisk {
    /// Open the master device on the QEMU data controller.
    ///
    /// # Safety
    /// The BSP must have exclusive use of the fixed ATA ports, with interrupts
    /// masked. No other controller instance may remain live.
    pub unsafe fn open() -> Result<Self, Error> {
        Self::at(0x170, 0x376)
    }

    /// # Safety
    /// The BSP owns the fixed VFS ATA ports with interrupts masked, and no
    /// other instance for this controller is live.
    pub unsafe fn open_vfs() -> Result<Self, Error> {
        Self::at(0x1e8, 0x3ee)
    }

    fn at(base: u16, control: u16) -> Result<Self, Error> {
        let disk = Self { base, control };
        output(disk.control, DISABLE_INTERRUPT);
        output(disk.base + DRIVE, MASTER_LBA);
        disk.settle();
        disk.wait(READY, false)?;
        Ok(disk)
    }

    /// Read the attached disk's actual size for GPT's last-LBA check.
    pub fn capacity(&mut self) -> Result<u64, Error> {
        self.wait(READY, false)?;
        output(self.base + DRIVE, MASTER_LBA);
        self.settle();
        self.wait(READY, false)?;
        for offset in SECTOR_COUNT..DRIVE {
            output(self.base + offset, 0);
        }
        output(self.base + COMMAND, IDENTIFY);
        self.settle();
        self.wait(READY | REQUEST, true)?;
        let identify = self.receive_sector()?;
        let word = |index: usize| {
            u16::from_le_bytes(identify[2 * index..2 * index + 2].try_into().unwrap())
        };
        if word(49) & (1 << 9) == 0 || word(106) & 0xd000 == 0x5000 {
            return Err(Error::Device);
        }
        let sectors = if word(83) & 0xc400 == 0x4400 {
            u64::from_le_bytes(identify[200..208].try_into().unwrap())
        } else {
            u64::from(u32::from_le_bytes(identify[120..124].try_into().unwrap()))
        };
        if !(1..=LBA28_SECTORS).contains(&sectors) {
            return Err(Error::Device);
        }
        Ok(sectors)
    }

    fn receive_sector(&self) -> Result<Sector, Error> {
        let mut result = [0; SECTOR_BYTES];
        for bytes in result.as_chunks_mut::<2>().0 {
            let word: u16;
            // SAFETY: The exclusive controller has a single read sector ready.
            unsafe {
                asm!("in ax, dx", in("dx") self.base, out("ax") word,
                    options(nomem, nostack, preserves_flags));
            }
            *bytes = word.to_le_bytes();
        }
        self.settle();
        self.wait(READY, true)?;
        Ok(result)
    }
}

impl BlockDevice for DataDisk {
    fn read(&mut self, sector: u32) -> Result<Sector, Error> {
        self.transfer(sector, READ_SECTOR)?;
        self.receive_sector()
    }

    fn write(&mut self, sector: u32, data: &Sector) -> Result<(), Error> {
        self.transfer(sector, WRITE_SECTOR)?;
        for &bytes in data.as_chunks::<2>().0 {
            let word = u16::from_le_bytes(bytes);
            // SAFETY: The exclusive controller has requested one write sector.
            unsafe {
                asm!("out dx, ax", in("dx") self.base, in("ax") word,
                    options(nomem, nostack, preserves_flags));
            }
        }
        self.settle();
        self.wait(READY, true)?;
        output(self.base + COMMAND, FLUSH_CACHE);
        self.settle();
        self.wait(READY, true)
    }
}

impl DataDisk {
    fn transfer(&mut self, sector: u32, command: u8) -> Result<(), Error> {
        if u64::from(sector) >= LBA28_SECTORS {
            return Err(Error::Device);
        }
        self.wait(READY, false)?;
        output(self.base + DRIVE, MASTER_LBA | ((sector >> 24) as u8));
        self.settle();
        self.wait(READY, false)?;
        output(self.base + SECTOR_COUNT, 1);
        for (index, byte) in sector.to_le_bytes()[..3].iter().enumerate() {
            output(self.base + LBA_LOW + index as u16, *byte);
        }
        output(self.base + COMMAND, command);
        self.settle();
        self.wait(READY | REQUEST, true)
    }

    fn settle(&self) {
        for _ in 0..4 {
            input(self.control);
        }
    }

    fn wait(&self, expected: u8, check_error: bool) -> Result<(), Error> {
        for _ in 0..POLL_LIMIT {
            let status = input(self.control);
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
}
