use std::collections::BTreeMap;

use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError, Extent, Slice},
    data,
    gpt::{self, DATA_TYPE, Error, Partition, Tables},
    media::{self, VOLUME_SECTORS},
};

const SECTORS: u64 = 40_960;
const LAST: u32 = SECTORS as u32 - 1;
const BACKUP_ARRAY: u32 = LAST - 32;
const START: u32 = 2048;
const END: u32 = START + VOLUME_SECTORS as u32 - 1;
const ESP: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];

struct Disk {
    sectors: BTreeMap<u32, Sector>,
    capacity: u64,
    accessed: Vec<u32>,
    failed_read: Option<u32>,
}

impl Disk {
    fn new(capacity: u64) -> Self {
        Self {
            sectors: BTreeMap::new(),
            capacity,
            accessed: Vec::new(),
            failed_read: None,
        }
    }

    fn fixture() -> Self {
        let mut disk = Self::new(SECTORS);
        let partitions = [
            partition(ESP, 1, 1024, START - 1),
            partition(DATA_TYPE, 2, START, END),
            partition([4; 16], 3, END + 1, END + 256),
        ];
        gpt::format(&mut &mut disk, SECTORS, [5; 16], &partitions).unwrap();
        disk.accessed.clear();
        disk
    }

    fn select(&mut self) -> Result<gpt::Selected, Error> {
        let mbr = self.sectors[&0];
        let capacity = self.capacity;
        let mut disk = self;
        gpt::discover(&mut disk, capacity, &mbr)
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u32) -> Result<Sector, BlockError> {
        assert!(u64::from(sector) < self.capacity);
        self.accessed.push(sector);
        if self.failed_read == Some(sector) {
            return Err(BlockError::Timeout);
        }
        Ok(self
            .sectors
            .get(&sector)
            .copied()
            .unwrap_or([0; SECTOR_BYTES]))
    }

    fn write(&mut self, sector: u32, bytes: &Sector) -> Result<(), BlockError> {
        assert!(u64::from(sector) < self.capacity);
        self.accessed.push(sector);
        self.sectors.insert(sector, *bytes);
        Ok(())
    }
}

fn partition(kind: [u8; 16], id: u8, first: u32, last: u32) -> Partition {
    Partition {
        kind,
        id: [id; 16],
        extent: Extent::new(u64::from(first), u64::from(last), SECTORS).unwrap(),
    }
}

fn seal_header(sector: &mut Sector) {
    sector[16..20].fill(0);
    let length = u32::from_le_bytes(sector[12..16].try_into().unwrap()) as usize;
    let checksum = gpt::crc32(&sector[..length]);
    sector[16..20].copy_from_slice(&checksum.to_le_bytes());
}

fn seal_entries(disk: &mut Disk, header: u32, entries: u32) {
    let bytes: Vec<_> = (entries..entries + 32)
        .flat_map(|sector| disk.sectors[&sector])
        .collect();
    let sector = disk.sectors.get_mut(&header).unwrap();
    sector[88..92].copy_from_slice(&gpt::crc32(&bytes).to_le_bytes());
    seal_header(sector);
}

#[test]
fn selects_by_type_and_confines_all_io_to_the_validated_slice() {
    assert_eq!(gpt::crc32(b"123456789"), 0xcbf4_3926);
    let mut disk = Disk::fixture();
    let before = disk.sectors.clone();
    let selected = disk.select().unwrap();
    assert_eq!(selected.tables, Tables::Both);
    assert_eq!(selected.partition.first(), START);
    assert_eq!(selected.partition.last(), END);
    assert_eq!(disk.sectors, before);
    let count = selected.partition.sectors() as u32;
    disk.accessed.clear();
    disk.sectors.insert(START - 1, [3; SECTOR_BYTES]);
    disk.sectors.insert(END + 1, [4; SECTOR_BYTES]);
    let mut slice = Slice::new(&mut disk, selected.partition);
    slice.write(0, &[5; SECTOR_BYTES]).unwrap();
    slice.write(count - 1, &[6; SECTOR_BYTES]).unwrap();
    assert_eq!(slice.read(count), Err(BlockError::Device));
    assert_eq!(
        slice.write(u32::MAX, &[9; SECTOR_BYTES]),
        Err(BlockError::Device)
    );
    assert_eq!(disk.accessed, [START, END]);
    assert_eq!(disk.sectors[&(START - 1)], [3; SECTOR_BYTES]);
    assert_eq!(disk.sectors[&(END + 1)], [4; SECTOR_BYTES]);
}

#[test]
fn uses_either_verified_copy_and_propagates_transport_failure() {
    let mut disk = Disk::fixture();
    disk.sectors.get_mut(&2).unwrap()[128 + 56] ^= 1;
    let damaged = disk.sectors.clone();
    assert_eq!(disk.select().unwrap().tables, Tables::Backup);
    assert_eq!(disk.sectors, damaged);
    disk.sectors.get_mut(&LAST).unwrap()[0] ^= 1;
    assert_eq!(disk.select(), Err(Error::NoValidCopy));
    let mut disk = Disk::fixture();
    disk.sectors.get_mut(&LAST).unwrap()[16] ^= 1;
    assert_eq!(disk.select().unwrap().tables, Tables::Primary);
    disk.failed_read = Some(LAST);
    assert_eq!(disk.select(), Err(Error::Block(BlockError::Timeout)));
}

#[test]
fn refuses_hybrid_mbr_and_conflicting_valid_mirrors() {
    let mut hybrid = Disk::fixture();
    hybrid.sectors.get_mut(&0).unwrap()[466] = 0x83;
    assert_eq!(hybrid.select(), Err(Error::ProtectiveMbr));
    let mut disk = Disk::fixture();
    disk.sectors.get_mut(&BACKUP_ARRAY).unwrap()[128 + 56] = b'Z';
    seal_entries(&mut disk, LAST, BACKUP_ARRAY);
    assert_eq!(disk.select(), Err(Error::Disagree));
}

#[test]
fn rejects_resealed_overlaps_reversed_and_out_of_bounds_partitions() {
    for (first, last) in [
        (0, u64::from(END)),
        (u64::from(START - 1), u64::from(END)),
        (u64::from(START), u64::from(END + 1)),
        (u64::from(START), u64::from(START - 1)),
        (u64::from(START), u64::from(BACKUP_ARRAY)),
        (u64::from(START), SECTORS),
        (u64::from(START), u64::MAX),
    ] {
        let mut disk = Disk::fixture();
        for (header, entries) in [(1, 2), (LAST, BACKUP_ARRAY)] {
            let sector = disk.sectors.get_mut(&entries).unwrap();
            sector[160..168].copy_from_slice(&first.to_le_bytes());
            sector[168..176].copy_from_slice(&last.to_le_bytes());
            seal_entries(&mut disk, header, entries);
        }
        let invalid = disk.sectors.clone();
        assert_eq!(disk.select(), Err(Error::NoValidCopy), "{first}..={last}");
        assert_eq!(disk.sectors, invalid);
    }
}

#[test]
fn checks_header_locations_and_table_sizes_before_reading_untrusted_lbas() {
    for (offset, value) in [
        (32, 3),
        (40, 1),
        (72, u64::MAX),
        (72, u64::from(START)),
        (80, u64::MAX),
    ] {
        let mut disk = Disk::fixture();
        let header = disk.sectors.get_mut(&1).unwrap();
        header[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        seal_header(header);
        disk.sectors.get_mut(&LAST).unwrap()[0] = 0;
        assert_eq!(disk.select(), Err(Error::NoValidCopy));
        assert_eq!(disk.accessed, [1, LAST]);
    }
    let mut disk = Disk::fixture();
    let header = disk.sectors.get_mut(&1).unwrap();
    header[12..16].copy_from_slice(&512_u32.to_le_bytes());
    header[92] = 1;
    seal_header(header);
    assert_eq!(disk.select().unwrap().tables, Tables::Backup);

    let mut disk = Disk::new((1 << 32) + 1);
    assert_eq!(
        gpt::discover(&mut &mut disk, (1 << 32) + 1, &[0; 512]),
        Err(Error::Capacity)
    );
    assert!(disk.accessed.is_empty());
}

#[test]
fn refuses_missing_duplicate_and_undersized_novaos_partitions() {
    let cases = [
        (
            [
                partition(ESP, 1, 1024, START - 1),
                partition([4; 16], 2, START, END),
            ],
            Error::MissingData,
        ),
        (
            [
                partition(DATA_TYPE, 1, 1024, START - 1),
                partition(DATA_TYPE, 2, START, END),
            ],
            Error::AmbiguousData,
        ),
    ];
    for (partitions, error) in cases {
        let mut disk = Disk::new(SECTORS);
        gpt::format(&mut &mut disk, SECTORS, [5; 16], &partitions).unwrap();
        assert_eq!(disk.select(), Err(error));
    }

    let mut disk = Disk::fixture();
    for (header, entries) in [(1, 2), (LAST, BACKUP_ARRAY)] {
        disk.sectors.get_mut(&entries).unwrap()[144..160].fill(1);
        seal_entries(&mut disk, header, entries);
    }
    assert_eq!(disk.select(), Err(Error::NoValidCopy));

    let mut disk = Disk::new(SECTORS);
    gpt::format(
        &mut &mut disk,
        SECTORS,
        [5; 16],
        &[partition(DATA_TYPE, 1, START, END - 1)],
    )
    .unwrap();
    assert_eq!(
        media::discover(&mut &mut disk, SECTORS),
        Err(media::Error::TooSmall)
    );
}

#[test]
fn discovers_raw_and_gpt_volumes_and_leaves_partition_tail_outside_the_view() {
    let mut raw = Disk::new(VOLUME_SECTORS);
    data::Volume::format(&mut raw).unwrap();
    let layout = media::discover(&mut &mut raw, VOLUME_SECTORS).unwrap();
    assert_eq!(layout.tables, None);
    assert_eq!(layout.extent.first(), 0);
    assert_eq!(layout.extent.sectors(), VOLUME_SECTORS);

    let mut disk = Disk::new(SECTORS);
    let partition = partition(DATA_TYPE, 1, START, END + 16);
    gpt::format(&mut &mut disk, SECTORS, [5; 16], &[partition]).unwrap();
    assert_eq!(
        media::discover(&mut &mut disk, SECTORS),
        Err(media::Error::Unformatted)
    );
    data::Volume::format(Slice::new(&mut disk, partition.extent)).unwrap();
    let layout = media::discover(&mut &mut disk, SECTORS).unwrap();
    assert_eq!(layout.tables, Some(Tables::Both));
    assert_eq!(layout.extent.last(), END);
    assert!(!disk.sectors.contains_key(&(END + 1)));
}
