pub const SECTOR_BYTES: usize = 512;
pub const DISK_BYTES: u64 = 1024 * 1024;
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
    let mut sector = [0; SECTOR_BYTES];
    sector[..RECORD_MAGIC.len()].copy_from_slice(RECORD_MAGIC);
    sector[8..16].copy_from_slice(&generation.to_le_bytes());
    sector[16] = text.len() as u8;
    sector[TEXT_OFFSET..TEXT_OFFSET + text.len()].copy_from_slice(text);
    let digest = checksum(&sector[..CHECKSUM_OFFSET]);
    sector[CHECKSUM_OFFSET..].copy_from_slice(&digest.to_le_bytes());
    Ok(sector)
}

fn decode(sector: &Sector) -> Option<Record<'_>> {
    let length = usize::from(sector[16]);
    if !sector.starts_with(RECORD_MAGIC) || !(1..=MAX_TEXT).contains(&length) {
        return None;
    }
    let generation = u64::from_le_bytes(sector[8..16].try_into().unwrap());
    let expected = u32::from_le_bytes(sector[CHECKSUM_OFFSET..].try_into().unwrap());
    let text = &sector[TEXT_OFFSET..TEXT_OFFSET + length];
    if generation == 0
        || checksum(&sector[..CHECKSUM_OFFSET]) != expected
        || !text.iter().copied().all(printable)
    {
        return None;
    }
    Some(Record { generation, text })
}

pub fn latest(sectors: &[Sector; 2]) -> Result<Option<(usize, Record<'_>)>, InvalidRecord> {
    let records = sectors.each_ref().map(decode);
    if let Some((index, record)) = records
        .into_iter()
        .enumerate()
        .filter_map(|(index, record)| Some((index, record?)))
        .max_by_key(|(_, record)| record.generation)
    {
        return Ok(Some((index, record)));
    }
    if sectors.iter().all(|sector| *sector == [0; SECTOR_BYTES]) {
        Ok(None)
    } else {
        Err(InvalidRecord)
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}
