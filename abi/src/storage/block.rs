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
