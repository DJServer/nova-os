use super::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    pub hits: u64,
    pub misses: u64,
    pub writes: u64,
    pub errors: u64,
}

/// A fixed-size, write-through cache for one exclusive block device view.
pub struct SectorCache<const N: usize> {
    tags: [Option<u64>; N],
    blocks: [Sector; N],
    stats: Stats,
}

impl<const N: usize> SectorCache<N> {
    pub const fn new() -> Self {
        assert!(N > 0);
        Self {
            tags: [None; N],
            blocks: [[0; SECTOR_BYTES]; N],
            stats: Stats {
                hits: 0,
                misses: 0,
                writes: 0,
                errors: 0,
            },
        }
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Every binding must refer to the same device and sector mapping. Access
    /// to that view must go through this cache while any tags remain valid.
    pub fn bind<D: BlockDevice>(&mut self, disk: D) -> Cached<'_, D, N> {
        Cached { disk, cache: self }
    }

    fn store(&mut self, index: usize, sector: u64, bytes: Sector) {
        self.blocks[index] = bytes;
        self.tags[index] = Some(sector);
    }

    fn device_failed(&mut self) {
        self.stats.errors = self.stats.errors.saturating_add(1);
        self.tags.fill(None);
    }
}

impl<const N: usize> Default for SectorCache<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Cached<'a, D, const N: usize> {
    disk: D,
    cache: &'a mut SectorCache<N>,
}

impl<D: BlockDevice, const N: usize> BlockDevice for Cached<'_, D, N> {
    fn read(&mut self, sector: u64) -> Result<Sector, Error> {
        let index = (sector % N as u64) as usize;
        if self.cache.tags[index] == Some(sector) {
            self.cache.stats.hits = self.cache.stats.hits.saturating_add(1);
            return Ok(self.cache.blocks[index]);
        }
        self.cache.stats.misses = self.cache.stats.misses.saturating_add(1);
        let bytes = self.disk.read(sector).inspect_err(|_| {
            self.cache.device_failed();
        })?;
        self.cache.store(index, sector, bytes);
        Ok(bytes)
    }

    fn write(&mut self, sector: u64, bytes: &Sector) -> Result<(), Error> {
        self.cache.stats.writes = self.cache.stats.writes.saturating_add(1);
        // The backend acknowledges both the write and flush before publishing
        // the bytes to readers. A failure can leave physical state ambiguous.
        self.disk.write(sector, bytes).inspect_err(|_| {
            self.cache.device_failed();
        })?;
        self.cache
            .store((sector % N as u64) as usize, sector, *bytes);
        Ok(())
    }
}
