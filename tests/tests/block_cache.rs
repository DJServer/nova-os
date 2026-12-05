use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error, Extent, Slice},
    cache::{SectorCache, Stats},
};

struct Disk {
    sectors: [[u8; SECTOR_BYTES]; 4],
    reads: Vec<u32>,
    writes: Vec<u32>,
    fail_read: bool,
    fail_flush: bool,
}

impl Default for Disk {
    fn default() -> Self {
        Self {
            sectors: [[0; SECTOR_BYTES]; 4],
            reads: Vec::new(),
            writes: Vec::new(),
            fail_read: false,
            fail_flush: false,
        }
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u32) -> Result<Sector, Error> {
        self.reads.push(sector);
        if self.fail_read {
            return Err(Error::Timeout);
        }
        Ok(self.sectors[sector as usize])
    }

    fn write(&mut self, sector: u32, bytes: &Sector) -> Result<(), Error> {
        self.writes.push(sector);
        self.sectors[sector as usize] = *bytes;
        if self.fail_flush {
            return Err(Error::Device);
        }
        Ok(())
    }
}

#[test]
fn repeated_reads_hit_across_bindings_and_colliding_tags_replace_each_other() {
    let mut disk = Disk::default();
    disk.sectors[1][0] = 7;
    disk.sectors[3][0] = 9;
    let extent = Extent::new(1, 3, 4).unwrap();
    let mut cache = SectorCache::<2>::new();

    assert_eq!(
        cache.bind(Slice::new(&mut disk, extent)).read(0).unwrap()[0],
        7
    );
    let mut view = cache.bind(Slice::new(&mut disk, extent));
    assert_eq!(view.read(0).unwrap()[0], 7);
    assert_eq!(view.read(2).unwrap()[0], 9);
    assert_eq!(view.read(0).unwrap()[0], 7);
    // The same tag index as sector 0 cannot bypass the partition boundary.
    assert_eq!(view.read(4), Err(Error::Device));
    assert_eq!(disk.reads, [1, 3, 1]);
    assert_eq!(
        cache.stats(),
        Stats {
            hits: 1,
            misses: 4,
            writes: 0,
            errors: 1
        }
    );
}

#[test]
fn every_write_reaches_the_device_and_acknowledged_bytes_replace_the_cached_value() {
    let mut disk = Disk::default();
    let mut cache = SectorCache::<2>::new();
    let mut view = cache.bind(&mut disk);
    assert_eq!(view.read(0), Ok([0; SECTOR_BYTES]));
    view.write(0, &[1; SECTOR_BYTES]).unwrap();
    view.write(0, &[2; SECTOR_BYTES]).unwrap();
    assert_eq!(view.read(0), Ok([2; SECTOR_BYTES]));
    assert_eq!(disk.reads, [0]);
    assert_eq!(disk.writes, [0, 0]);
    assert_eq!(disk.sectors[0], [2; SECTOR_BYTES]);
}

#[test]
fn ambiguous_flush_and_read_timeout_discard_the_entire_cache() {
    let mut disk = Disk {
        fail_flush: true,
        ..Disk::default()
    };
    let mut cache = SectorCache::<2>::new();
    let mut view = cache.bind(&mut disk);
    view.read(0).unwrap();
    view.read(1).unwrap();
    assert_eq!(view.write(0, &[3; SECTOR_BYTES]), Err(Error::Device));
    assert_eq!(view.read(0), Ok([3; SECTOR_BYTES]));
    view.read(1).unwrap();
    assert_eq!(disk.reads, [0, 1, 0, 1]);

    disk.fail_read = true;
    assert_eq!(cache.bind(&mut disk).read(2), Err(Error::Timeout));
    disk.fail_read = false;
    let mut view = cache.bind(&mut disk);
    view.read(0).unwrap();
    view.read(1).unwrap();
    view.read(2).unwrap();
    assert_eq!(disk.reads, [0, 1, 0, 1, 2, 0, 1, 2]);
    assert_eq!(
        cache.stats(),
        Stats {
            hits: 0,
            misses: 8,
            writes: 1,
            errors: 2
        }
    );
}
