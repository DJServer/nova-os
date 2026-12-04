use super::{SECTOR_BYTES, block::Error};

pub const PAGE_BYTES: usize = 4096;
pub const RING_BYTES: usize = 3 * PAGE_BYTES;
pub const DMA_BYTES: usize = RING_BYTES + PAGE_BYTES;
const DMA_LIMIT: u64 = 1 << 44;
const DESCRIPTOR_BYTES: usize = 16;
const DATA_OFFSET: usize = RING_BYTES + 64;
const STATUS_OFFSET: usize = RING_BYTES + 16;

pub const READ_ONLY: u32 = 1 << 5;
pub const FLUSH: u32 = 1 << 9;

/// A writable device must support a flush before it can back a durable volume.
pub fn features(offered: u32) -> Result<u32, Error> {
    let negotiated = offered & (READ_ONLY | FLUSH);
    if negotiated == 0 {
        return Err(Error::Device);
    }
    Ok(negotiated)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    count: u16,
    pub available: usize,
    pub used: usize,
}

impl Layout {
    pub fn new(count: u16) -> Option<Self> {
        if !(4..=256).contains(&count) || !count.is_power_of_two() {
            return None;
        }
        let entries = usize::from(count);
        let available = entries * DESCRIPTOR_BYTES;
        let used = (available + 2 * (3 + entries)).next_multiple_of(PAGE_BYTES);
        if used + 6 + 8 * entries > RING_BYTES {
            return None;
        }
        Some(Self {
            count,
            available,
            used,
        })
    }

    pub fn available_slot(self, index: u16) -> usize {
        self.available + 4 + 2 * usize::from(index % self.count)
    }

    pub fn used_slot(self, index: u16) -> usize {
        self.used + 4 + 8 * usize::from(index % self.count)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaAddress(u64);

impl DmaAddress {
    pub fn new(physical: u64) -> Option<Self> {
        (physical != 0
            && physical.is_multiple_of(PAGE_BYTES as u64)
            && physical <= DMA_LIMIT - DMA_BYTES as u64)
            .then_some(Self(physical))
    }

    pub fn pfn(self) -> u32 {
        (self.0 / PAGE_BYTES as u64) as u32
    }
}

#[derive(Clone, Copy)]
pub enum Operation {
    Read(u32),
    Write(u32),
    Flush,
}

impl Operation {
    /// Bytes the device must report writing into the device-writable buffers
    /// of a completed request: the sector for a read, plus the status byte.
    pub fn written_bytes(self) -> u32 {
        match self {
            Self::Read(_) => SECTOR_BYTES as u32 + 1,
            Self::Write(_) | Self::Flush => 1,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub address: u64,
    pub length: u32,
    pub flags: u16,
    pub next: u16,
}

const _: () = assert!(size_of::<Descriptor>() == DESCRIPTOR_BYTES);
const NEXT: u16 = 1;
const DEVICE_WRITES: u16 = 2;

pub struct Request {
    pub header: [u8; 16],
    pub descriptors: [Descriptor; 3],
}

impl Request {
    pub fn new(operation: Operation, capacity: u64, dma: DmaAddress) -> Result<Self, Error> {
        let (command, sector) = match operation {
            Operation::Read(sector) => (0_u32, u64::from(sector)),
            Operation::Write(sector) => (1, u64::from(sector)),
            Operation::Flush => (4, 0),
        };
        if !matches!(operation, Operation::Flush) && sector >= capacity {
            return Err(Error::Device);
        }
        let mut header = [0; 16];
        header[..4].copy_from_slice(&command.to_le_bytes());
        header[8..].copy_from_slice(&sector.to_le_bytes());
        let status = Descriptor {
            address: dma.0 + STATUS_OFFSET as u64,
            length: 1,
            flags: DEVICE_WRITES,
            next: 0,
        };
        let data = Descriptor {
            address: dma.0 + DATA_OFFSET as u64,
            length: SECTOR_BYTES as u32,
            flags: NEXT
                | if matches!(operation, Operation::Read(_)) {
                    DEVICE_WRITES
                } else {
                    0
                },
            next: 2,
        };
        Ok(Self {
            header,
            descriptors: [
                Descriptor {
                    address: dma.0 + RING_BYTES as u64,
                    length: 16,
                    flags: NEXT,
                    next: 1,
                },
                if matches!(operation, Operation::Flush) {
                    status
                } else {
                    data
                },
                status,
            ],
        })
    }
}

pub const HEADER: usize = RING_BYTES;
pub const STATUS: usize = STATUS_OFFSET;
pub const DATA: usize = DATA_OFFSET;

/// Only descriptor zero can complete, and there is one outstanding chain.
pub fn completion_pending(consumed: u16, used: u16) -> Result<bool, Error> {
    if used == consumed {
        Ok(true)
    } else if used == consumed.wrapping_add(1) {
        Ok(false)
    } else {
        Err(Error::Device)
    }
}
