use super::Sector;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Absent,
    Device,
    Timeout,
}

/// A device with 512-byte logical sectors.
pub trait BlockDevice {
    fn read(&mut self, sector: u64) -> Result<Sector, Error>;

    /// On success, the device has acknowledged the write and its cache flush.
    fn write(&mut self, sector: u64, data: &Sector) -> Result<(), Error>;
}

/// A nonempty extent of a device's sectors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    first: u64,
    last: u64,
}

impl Extent {
    pub fn new(first: u64, last: u64, capacity: u64) -> Option<Self> {
        if first > last || last >= capacity {
            return None;
        }
        Some(Self { first, last })
    }

    pub fn first(self) -> u64 {
        self.first
    }

    pub fn last(self) -> u64 {
        self.last
    }

    pub fn sectors(self) -> u64 {
        self.last - self.first + 1
    }

    fn translate(self, sector: u64) -> Result<u64, Error> {
        self.first
            .checked_add(sector)
            .filter(|&physical| physical <= self.last)
            .ok_or(Error::Device)
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

/// A sector-zero-relative view whose requests cannot leave the chosen extent.
pub struct Slice<D> {
    disk: D,
    extent: Extent,
}

impl<D> Slice<D> {
    pub fn new(disk: D, extent: Extent) -> Self {
        Self { disk, extent }
    }
}

impl<D: BlockDevice> BlockDevice for Slice<D> {
    fn read(&mut self, sector: u64) -> Result<Sector, Error> {
        self.disk.read(self.extent.translate(sector)?)
    }

    fn write(&mut self, sector: u64, data: &Sector) -> Result<(), Error> {
        self.disk.write(self.extent.translate(sector)?, data)
    }
}
