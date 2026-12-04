use super::Sector;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Absent,
    Device,
    Timeout,
}

/// A device with 512-byte logical sectors.
pub trait BlockDevice {
    fn read(&mut self, sector: u32) -> Result<Sector, Error>;

    /// On success, the device has acknowledged the write and its cache flush.
    fn write(&mut self, sector: u32, data: &Sector) -> Result<(), Error>;
}

/// A nonempty extent addressable through the current 32-bit block interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    first: u32,
    last: u32,
}

impl Extent {
    pub fn new(first: u64, last: u64, capacity: u64) -> Option<Self> {
        if first > last || last >= capacity {
            return None;
        }
        Some(Self {
            first: u32::try_from(first).ok()?,
            last: u32::try_from(last).ok()?,
        })
    }

    pub fn first(self) -> u32 {
        self.first
    }

    pub fn last(self) -> u32 {
        self.last
    }

    pub fn sectors(self) -> u64 {
        u64::from(self.last) - u64::from(self.first) + 1
    }

    fn translate(self, sector: u32) -> Result<u32, Error> {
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
    fn read(&mut self, sector: u32) -> Result<Sector, Error> {
        self.disk.read(self.extent.translate(sector)?)
    }

    fn write(&mut self, sector: u32, data: &Sector) -> Result<(), Error> {
        self.disk.write(self.extent.translate(sector)?, data)
    }
}
