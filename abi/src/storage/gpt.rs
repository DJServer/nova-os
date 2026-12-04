use super::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError, Extent},
};

pub type Guid = [u8; 16];

// a1ff6ffd-ea75-452f-8e1e-fbbf9705fc5f, in GPT's mixed-endian encoding.
pub const DATA_TYPE: Guid = [
    0xfd, 0x6f, 0xff, 0xa1, 0x75, 0xea, 0x2f, 0x45, 0x8e, 0x1e, 0xfb, 0xbf, 0x97, 0x05, 0xfc, 0x5f,
];

const SIGNATURE: &[u8; 8] = b"EFI PART";
const REVISION: u32 = 0x10000;
const HEADER_BYTES: usize = 92;
const ENTRY_BYTES: usize = 128;
const ENTRIES: usize = 128;
const ENTRIES_PER_SECTOR: usize = SECTOR_BYTES / ENTRY_BYTES;
const TABLE_SECTORS: u32 = (ENTRY_BYTES * ENTRIES / SECTOR_BYTES) as u32;
const FIRST_USABLE: u32 = 2 + TABLE_SECTORS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Block(BlockError),
    Capacity,
    ProtectiveMbr,
    NoValidCopy,
    Disagree,
    MissingData,
    AmbiguousData,
    InvalidTable,
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tables {
    Both,
    Primary,
    Backup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selected {
    pub partition: Extent,
    pub tables: Tables,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Partition {
    pub kind: Guid,
    pub id: Guid,
    pub extent: Extent,
}

#[derive(Clone, Copy)]
enum Side {
    Primary,
    Backup,
}

#[derive(Clone, Copy)]
struct Header {
    usable: Extent,
    disk_id: Guid,
    table: u32,
    count: usize,
    checksum: u32,
}

struct Validated {
    header: Header,
    data: Result<Extent, Error>,
}

/// Select one NovaOS data partition on a 512-byte GPT disk. Discovery is read-only.
/// The device capacity comes from the controller or the host image's actual length.
pub fn discover(
    disk: &mut impl BlockDevice,
    capacity: u64,
    mbr: &Sector,
) -> Result<Selected, Error> {
    let last = last_lba(capacity)?;
    if !valid_protective_mbr(mbr, last) {
        return Err(Error::ProtectiveMbr);
    }
    let primary = read_copy(disk, Side::Primary, last)?;
    let backup = read_copy(disk, Side::Backup, last)?;
    let (valid, tables) = match (primary, backup) {
        (Some(primary), Some(backup)) => {
            if !agree(disk, primary.header, backup.header)? {
                return Err(Error::Disagree);
            }
            (primary, Tables::Both)
        }
        (Some(primary), None) => (primary, Tables::Primary),
        (None, Some(backup)) => (backup, Tables::Backup),
        (None, None) => return Err(Error::NoValidCopy),
    };
    Ok(Selected {
        partition: valid.data?,
        tables,
    })
}

/// Only a protective MBR can start GPT discovery. Hybrid disks fail validation.
pub fn has_protective_entry(mbr: &Sector) -> bool {
    mbr[446..510]
        .as_chunks::<16>()
        .0
        .iter()
        .any(|entry| entry[4] == 0xee)
}

fn valid_protective_mbr(mbr: &Sector, last: u32) -> bool {
    if mbr[510..] != [0x55, 0xaa] {
        return false;
    }
    let mut found = false;
    for entry in mbr[446..510].as_chunks::<16>().0 {
        if *entry == [0; 16] {
            continue;
        }
        if found
            || entry[0] != 0
            || entry[4] != 0xee
            || le32(entry, 8) != 1
            || le32(entry, 12) != last
        {
            return false;
        }
        found = true;
    }
    found
}

fn last_lba(capacity: u64) -> Result<u32, Error> {
    capacity
        .checked_sub(1)
        .and_then(|last| u32::try_from(last).ok())
        .filter(|&last| last > FIRST_USABLE + TABLE_SECTORS)
        .ok_or(Error::Capacity)
}

fn read_copy(
    disk: &mut impl BlockDevice,
    side: Side,
    last: u32,
) -> Result<Option<Validated>, Error> {
    let current = match side {
        Side::Primary => 1,
        Side::Backup => last,
    };
    let sector = disk.read(current)?;
    let Some(header) = decode_header(sector, side, last) else {
        return Ok(None);
    };
    match validate_entries(disk, header) {
        Ok(data) => Ok(Some(Validated { header, data })),
        Err(Error::InvalidTable) => Ok(None),
        Err(error) => Err(error),
    }
}

fn decode_header(mut sector: Sector, side: Side, last: u32) -> Option<Header> {
    let size = le32(&sector, 12) as usize;
    if !sector.starts_with(SIGNATURE)
        || le32(&sector, 8) != REVISION
        || !(HEADER_BYTES..=SECTOR_BYTES).contains(&size)
        || le32(&sector, 20) != 0
        || sector[HEADER_BYTES..].iter().any(|&byte| byte != 0)
    {
        return None;
    }
    let expected = le32(&sector, 16);
    sector[16..20].fill(0);
    if crc32(&sector[..size]) != expected {
        return None;
    }
    let (current, alternate) = match side {
        Side::Primary => (1, last),
        Side::Backup => (last, 1),
    };
    if le64(&sector, 24) != u64::from(current) || le64(&sector, 32) != u64::from(alternate) {
        return None;
    }
    let capacity = u64::from(last) + 1;
    let usable = Extent::new(le64(&sector, 40), le64(&sector, 48), capacity)?;
    if usable.first() < FIRST_USABLE || usable.last() >= last - TABLE_SECTORS {
        return None;
    }
    let disk_id = sector[56..72].try_into().unwrap();
    let table = u32::try_from(le64(&sector, 72)).ok()?;
    let count = le32(&sector, 80) as usize;
    if disk_id == [0; 16]
        || !(1..=ENTRIES).contains(&count)
        || le32(&sector, 84) != ENTRY_BYTES as u32
    {
        return None;
    }
    // Reserve the 16 KiB table area even when a header declares fewer entries.
    let end = table.checked_add(TABLE_SECTORS)?;
    let placed = match side {
        Side::Primary => table > current && end <= usable.first(),
        Side::Backup => table > usable.last() && end <= current,
    };
    placed.then_some(Header {
        usable,
        disk_id,
        table,
        count,
        checksum: le32(&sector, 88),
    })
}

fn validate_entries(
    disk: &mut impl BlockDevice,
    header: Header,
) -> Result<Result<Extent, Error>, Error> {
    let mut entries: [Option<Partition>; ENTRIES] = [None; ENTRIES];
    let mut checksum = u32::MAX;
    let mut data = Err(Error::MissingData);
    for (index, group) in entries[..header.count]
        .chunks_mut(ENTRIES_PER_SECTOR)
        .enumerate()
    {
        let sector = disk.read(header.table + index as u32)?;
        let declared = &sector[..group.len() * ENTRY_BYTES];
        checksum = crc_extend(checksum, declared);
        for (output, bytes) in group.iter_mut().zip(declared.as_chunks::<ENTRY_BYTES>().0) {
            let kind: Guid = bytes[..16].try_into().unwrap();
            if kind == [0; 16] {
                continue;
            }
            let id: Guid = bytes[16..32].try_into().unwrap();
            let extent = Extent::new(
                le64(bytes, 32),
                le64(bytes, 40),
                u64::from(header.usable.last()) + 1,
            )
            .ok_or(Error::InvalidTable)?;
            if id == [0; 16] || extent.first() < header.usable.first() {
                return Err(Error::InvalidTable);
            }
            if kind == DATA_TYPE {
                // This type has no assigned attribute bits in the current format.
                if le64(bytes, 48) != 0 {
                    return Err(Error::InvalidTable);
                }
                data = match data {
                    Err(Error::MissingData) => Ok(extent),
                    _ => Err(Error::AmbiguousData),
                };
            }
            *output = Some(Partition { kind, id, extent });
        }
    }
    if !checksum != header.checksum || conflicting_entries(&entries[..header.count]) {
        return Err(Error::InvalidTable);
    }
    Ok(data)
}

fn conflicting_entries(entries: &[Option<Partition>]) -> bool {
    entries.iter().enumerate().any(|(index, entry)| {
        entry.is_some_and(|entry| {
            entries[..index]
                .iter()
                .flatten()
                .any(|previous| entry.id == previous.id || entry.extent.overlaps(previous.extent))
        })
    })
}

fn agree(disk: &mut impl BlockDevice, primary: Header, backup: Header) -> Result<bool, Error> {
    if primary.usable != backup.usable
        || primary.disk_id != backup.disk_id
        || primary.count != backup.count
        || primary.checksum != backup.checksum
    {
        return Ok(false);
    }
    let length = primary.count * ENTRY_BYTES;
    for index in 0..length.div_ceil(SECTOR_BYTES) {
        let count = (length - index * SECTOR_BYTES).min(SECTOR_BYTES);
        if disk.read(primary.table + index as u32)?[..count]
            != disk.read(backup.table + index as u32)?[..count]
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Publish a protective MBR and mirrored GPT on an unpublished disk.
/// This formatter does not touch any sector in the usable range.
pub fn format(
    disk: &mut impl BlockDevice,
    capacity: u64,
    disk_id: Guid,
    partitions: &[Partition],
) -> Result<(), Error> {
    let last = last_lba(capacity)?;
    let usable = Extent::new(
        u64::from(FIRST_USABLE),
        u64::from(last - TABLE_SECTORS - 1),
        capacity,
    )
    .ok_or(Error::Capacity)?;
    if disk_id == [0; 16]
        || partitions.len() > ENTRIES
        || partitions.iter().enumerate().any(|(index, entry)| {
            entry.kind == [0; 16]
                || entry.id == [0; 16]
                || entry.extent.first() < usable.first()
                || entry.extent.last() > usable.last()
                || partitions[..index]
                    .iter()
                    .any(|other| entry.id == other.id || entry.extent.overlaps(other.extent))
        })
    {
        return Err(Error::InvalidTable);
    }
    let primary = 2;
    let backup = last - TABLE_SECTORS;
    let mut checksum = u32::MAX;
    for index in 0..TABLE_SECTORS {
        let mut sector = [0; SECTOR_BYTES];
        let first = index as usize * ENTRIES_PER_SECTOR;
        for (entry, bytes) in partitions
            .iter()
            .skip(first)
            .zip(sector.as_chunks_mut::<ENTRY_BYTES>().0)
        {
            bytes[..16].copy_from_slice(&entry.kind);
            bytes[16..32].copy_from_slice(&entry.id);
            bytes[32..40].copy_from_slice(&u64::from(entry.extent.first()).to_le_bytes());
            bytes[40..48].copy_from_slice(&u64::from(entry.extent.last()).to_le_bytes());
            if entry.kind == DATA_TYPE {
                for (unit, output) in "NovaOS Data"
                    .encode_utf16()
                    .zip(bytes[56..].as_chunks_mut::<2>().0)
                {
                    *output = unit.to_le_bytes();
                }
            }
        }
        checksum = crc_extend(checksum, &sector);
        disk.write(backup + index, &sector)?;
    }
    let mut header = Header {
        usable,
        disk_id,
        table: backup,
        count: ENTRIES,
        checksum: !checksum,
    };
    disk.write(last, &encode_header(header, last, 1))?;
    for index in 0..TABLE_SECTORS {
        let sector = disk.read(backup + index)?;
        disk.write(primary + index, &sector)?;
    }
    header.table = primary;
    disk.write(1, &encode_header(header, 1, last))?;
    let mut mbr = [0; SECTOR_BYTES];
    let entry = &mut mbr[446..462];
    entry[1..4].copy_from_slice(&[0, 2, 0]);
    entry[4] = 0xee;
    let cylinder = last / (255 * 63);
    if cylinder > 1023 {
        entry[5..8].fill(0xff);
    } else {
        entry[5] = ((last / 63) % 255) as u8;
        entry[6] = (last % 63 + 1) as u8 | (((cylinder >> 8) << 6) as u8);
        entry[7] = cylinder as u8;
    }
    entry[8..12].copy_from_slice(&1_u32.to_le_bytes());
    entry[12..16].copy_from_slice(&last.to_le_bytes());
    mbr[510..].copy_from_slice(&[0x55, 0xaa]);
    Ok(disk.write(0, &mbr)?)
}

fn encode_header(header: Header, current: u32, alternate: u32) -> Sector {
    let mut sector = [0; SECTOR_BYTES];
    sector[..8].copy_from_slice(SIGNATURE);
    sector[8..12].copy_from_slice(&REVISION.to_le_bytes());
    sector[12..16].copy_from_slice(&(HEADER_BYTES as u32).to_le_bytes());
    sector[24..32].copy_from_slice(&u64::from(current).to_le_bytes());
    sector[32..40].copy_from_slice(&u64::from(alternate).to_le_bytes());
    sector[40..48].copy_from_slice(&u64::from(header.usable.first()).to_le_bytes());
    sector[48..56].copy_from_slice(&u64::from(header.usable.last()).to_le_bytes());
    sector[56..72].copy_from_slice(&header.disk_id);
    sector[72..80].copy_from_slice(&u64::from(header.table).to_le_bytes());
    sector[80..84].copy_from_slice(&(header.count as u32).to_le_bytes());
    sector[84..88].copy_from_slice(&(ENTRY_BYTES as u32).to_le_bytes());
    sector[88..92].copy_from_slice(&header.checksum.to_le_bytes());
    let checksum = crc32(&sector[..HEADER_BYTES]);
    sector[16..20].copy_from_slice(&checksum.to_le_bytes());
    sector
}

pub fn crc32(bytes: &[u8]) -> u32 {
    !crc_extend(u32::MAX, bytes)
}

fn crc_extend(initial: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(initial, |mut crc, &byte| {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0_u32.wrapping_sub(crc & 1));
        }
        crc
    })
}

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn le64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
