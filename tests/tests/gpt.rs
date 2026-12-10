use std::collections::BTreeMap;

use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError, Extent, Slice},
    data,
    gpt::{self, DATA_TYPE, Error, Partition, Tables},
    media::{self, VOLUME_SECTORS},
};

const SECTORS: u64 = 40_960;
const LAST: u64 = SECTORS - 1;
const BACKUP_ARRAY: u64 = LAST - 32;
const START: u64 = 2048;
const END: u64 = START + VOLUME_SECTORS - 1;
const ESP: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];

struct Disk {
    sectors: BTreeMap<u64, Sector>,
    capacity: u64,
    accessed: Vec<u64>,
    failed_read: Option<u64>,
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
    fn read(&mut self, sector: u64) -> Result<Sector, BlockError> {
        assert!(sector < self.capacity);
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

    fn write(&mut self, sector: u64, bytes: &Sector) -> Result<(), BlockError> {
        assert!(sector < self.capacity);
        self.accessed.push(sector);
        self.sectors.insert(sector, *bytes);
        Ok(())
    }
}

fn partition(kind: [u8; 16], id: u8, first: u64, last: u64) -> Partition {
    Partition {
        kind,
        id: [id; 16],
        extent: Extent::new(first, last, u64::MAX).unwrap(),
    }
}

fn seal_header(sector: &mut Sector) {
    sector[16..20].fill(0);
    let length = u32::from_le_bytes(sector[12..16].try_into().unwrap()) as usize;
    let checksum = gpt::crc32(&sector[..length]);
    sector[16..20].copy_from_slice(&checksum.to_le_bytes());
}

fn seal_entries(disk: &mut Disk, header: u64, entries: u64) {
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
    let count = selected.partition.sectors();
    disk.accessed.clear();
    disk.sectors.insert(START - 1, [3; SECTOR_BYTES]);
    disk.sectors.insert(END + 1, [4; SECTOR_BYTES]);
    let mut slice = Slice::new(&mut disk, selected.partition);
    slice.write(0, &[5; SECTOR_BYTES]).unwrap();
    slice.write(count - 1, &[6; SECTOR_BYTES]).unwrap();
    assert_eq!(slice.read(count), Err(BlockError::Device));
    assert_eq!(
        slice.write(u64::MAX, &[9; SECTOR_BYTES]),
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
        (0, END),
        ((START - 1), END),
        (START, (END + 1)),
        (START, (START - 1)),
        (START, BACKUP_ARRAY),
        (START, SECTORS),
        (START, u64::MAX),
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
        (72, START),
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

    let mut disk = Disk::new(FIRST_USABLE_TEST);
    assert_eq!(
        gpt::discover(&mut &mut disk, FIRST_USABLE_TEST, &[0; 512]),
        Err(Error::Capacity)
    );
    assert!(disk.accessed.is_empty());
}

const FIRST_USABLE_TEST: u64 = 66;

#[test]
fn finds_a_partition_beyond_32_bit_sector_addresses() {
    // A disk of just over 4 TiB, whose last LBA's low 32 bits are not all
    // ones, with the data partition above sector 2^32.
    let sectors = (1 << 33) + 4096;
    let first = (1 << 32) + 2048;
    let last = first + (1 << 31);
    let mut disk = Disk::new(sectors);
    gpt::format(
        &mut &mut disk,
        sectors,
        [5; 16],
        &[partition(DATA_TYPE, 2, first, last)],
    )
    .unwrap();
    // The protective MBR's size saturates at 32 bits.
    let mbr = disk.sectors[&0];
    assert_eq!(&mbr[458..462], &u32::MAX.to_le_bytes());
    let selected = gpt::discover(&mut &mut disk, sectors, &mbr).unwrap();
    assert_eq!(selected.partition.first(), first);
    assert_eq!(selected.partition.last(), last);
    assert_eq!(selected.tables, Tables::Both);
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
        Err(media::Error::Unformatted)
    );
    // A version-1 header in a partition shorter than the format is refused.
    let mut raw = Disk::new(VOLUME_SECTORS);
    data::Volume::format(&mut raw).unwrap();
    disk.sectors.insert(START, raw.sectors[&0]);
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
