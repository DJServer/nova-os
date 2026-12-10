pub mod binary;
pub mod block;
pub mod cache;
mod catalog;
pub mod data;
pub mod data_volume;
pub mod files;
pub mod gpt;
pub mod installed;
pub mod listing;
pub mod media;
pub mod v2;
pub mod vfs_packages;
pub mod virtio;
pub mod volume;

pub use catalog::CATALOG_SECTORS;

pub const SECTOR_BYTES: usize = 512;
pub const LEGACY_DISK_BYTES: u64 = 1024 * 1024;
pub const DISK_BYTES: u64 = 4 * LEGACY_DISK_BYTES;
pub const MAX_TEXT: usize = 64;
pub const RECORD_SECTORS: [u32; 2] = [1, 2];

pub type Sector = [u8; SECTOR_BYTES];
const DISK_MAGIC: &[u8; 9] = b"NOVA-DATA";
const RECORD_MAGIC: &[u8; 8] = b"NOVA-REC";
const TEXT_OFFSET: usize = 17;
const CHECKSUM_OFFSET: usize = SECTOR_BYTES - 4;

pub fn header() -> Sector {
    let mut sector = [0; SECTOR_BYTES];
    sector[..DISK_MAGIC.len()].copy_from_slice(DISK_MAGIC);
    sector[DISK_MAGIC.len()] = 1;
    sector
}

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidRecord;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub generation: u64,
    pub text: &'a [u8],
}

pub fn printable(byte: u8) -> bool {
    (b' '..=b'~').contains(&byte)
}

pub fn encode(generation: u64, text: &[u8]) -> Result<Sector, InvalidRecord> {
    if generation == 0
        || !(1..=MAX_TEXT).contains(&text.len())
        || !text.iter().copied().all(printable)
    {
        return Err(InvalidRecord);
    }
    let mut sector = record_sector(RECORD_MAGIC, generation);
    sector[16] = text.len() as u8;
    sector[TEXT_OFFSET..TEXT_OFFSET + text.len()].copy_from_slice(text);
    Ok(seal(sector))
}

fn decode(sector: &Sector) -> Option<Record<'_>> {
    let length = usize::from(sector[16]);
    if !(1..=MAX_TEXT).contains(&length) {
        return None;
    }
    let generation = record_generation(sector, RECORD_MAGIC)?;
    let text = &sector[TEXT_OFFSET..TEXT_OFFSET + length];
    if !text.iter().copied().all(printable) {
        return None;
    }
    Some(Record { generation, text })
}

pub fn latest(sectors: &[Sector; 2]) -> Result<Option<(usize, Record<'_>)>, InvalidRecord> {
    Ok(latest_record(sectors, |sector| {
        let record = decode(sector)?;
        Some((record.generation, record))
    })?
    .map(|(index, _, record)| (index, record)))
}

fn latest_record<'a, T>(
    sectors: &'a [Sector; 2],
    decode: impl Fn(&'a Sector) -> Option<(u64, T)>,
) -> Result<Option<(usize, u64, T)>, InvalidRecord> {
    if let Some(record) = sectors
        .iter()
        .enumerate()
        .filter_map(|(index, sector)| {
            let (generation, record) = decode(sector)?;
            Some((index, generation, record))
        })
        .max_by_key(|(_, generation, _)| *generation)
    {
        return Ok(Some(record));
    }
    if sectors.iter().all(|sector| *sector == [0; SECTOR_BYTES]) {
        Ok(None)
    } else {
        Err(InvalidRecord)
    }
}

fn record_sector(magic: &[u8; 8], generation: u64) -> Sector {
    let mut sector = [0; SECTOR_BYTES];
    sector[..8].copy_from_slice(magic);
    sector[8..16].copy_from_slice(&generation.to_le_bytes());
    sector
}

fn seal(mut sector: Sector) -> Sector {
    let digest = checksum(&sector[..CHECKSUM_OFFSET]);
    sector[CHECKSUM_OFFSET..].copy_from_slice(&digest.to_le_bytes());
    sector
}

fn record_generation(sector: &Sector, magic: &[u8; 8]) -> Option<u64> {
    if !sector.starts_with(magic) {
        return None;
    }
    let generation = u64::from_le_bytes(sector[8..16].try_into().unwrap());
    let expected = u32::from_le_bytes(sector[CHECKSUM_OFFSET..].try_into().unwrap());
    (generation != 0 && checksum(&sector[..CHECKSUM_OFFSET]) == expected).then_some(generation)
}

fn checksum(bytes: &[u8]) -> u32 {
    checksum_extend(0x811c9dc5, bytes)
}

fn checksum_extend(seed: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(seed, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}
