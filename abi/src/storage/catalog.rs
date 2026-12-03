use crate::ramfs::{MAX_NAME, valid_name};

use super::{
    CHECKSUM_OFFSET, SECTOR_BYTES, Sector, checksum,
    files::{MAX_FILES, MAX_SAVED_FILE_TEXT, SAVED_PACKED_BYTES, SavedDirectory},
    record_generation, record_sector, seal,
};

const MAGIC: &[u8; 8] = b"NOVA-FS4";
const COUNT: usize = 16;
const PAYLOAD_CHECKSUM: usize = 17;
const FIRST_ENTRY: usize = PAYLOAD_CHECKSUM + 4;
const ENTRY_HEADER: usize = 3;
pub(super) const PAYLOAD_SECTORS: usize = SAVED_PACKED_BYTES / SECTOR_BYTES;
pub const CATALOG_SECTORS: [u32; 2] = [13, 14 + PAYLOAD_SECTORS as u32];
const _: () = assert!(FIRST_ENTRY + MAX_FILES * (MAX_NAME + ENTRY_HEADER) <= CHECKSUM_OFFSET);

pub(super) type Payload = [Sector; PAYLOAD_SECTORS];

pub(super) struct Catalog<'a> {
    pub generation: u64,
    bytes: &'a Sector,
    pub payload_len: usize,
}

impl<'a> Catalog<'a> {
    pub fn decode(bytes: &'a Sector) -> Option<Self> {
        let generation = record_generation(bytes, MAGIC)?;
        let count = usize::from(bytes[COUNT]);
        if count > MAX_FILES {
            return None;
        }

        let mut entries = &bytes[FIRST_ENTRY..CHECKSUM_OFFSET];
        let mut payload_len = 0;
        let mut directory_len = 0;
        for _ in 0..count {
            let ((name, length), rest) = entry(entries)?;
            payload_len += length;
            directory_len += ENTRY_HEADER + name.len() + length;
            entries = rest;
        }
        if directory_len > SAVED_PACKED_BYTES {
            return None;
        }
        Some(Self {
            generation,
            bytes,
            payload_len,
        })
    }

    pub fn fill(&self, payload: &Payload) -> Option<SavedDirectory> {
        let mut contents = &payload.as_flattened()[..self.payload_len];
        let expected =
            u32::from_le_bytes(self.bytes[PAYLOAD_CHECKSUM..FIRST_ENTRY].try_into().ok()?);
        if checksum(contents) != expected {
            return None;
        }

        let mut directory = SavedDirectory::new();
        let mut entries = &self.bytes[FIRST_ENTRY..CHECKSUM_OFFSET];
        for _ in 0..self.bytes[COUNT] {
            let ((name, length), rest) = entry(entries)?;
            if directory.find(name).is_some() {
                return None;
            }
            let (data, remaining) = contents.split_at(length);
            directory.write(name, data).ok()?;
            contents = remaining;
            entries = rest;
        }
        Some(directory)
    }
}

pub(super) fn encode(
    directory: &SavedDirectory,
    generation: u64,
    payload: &mut Payload,
) -> (Sector, usize) {
    let mut catalog = record_sector(MAGIC, generation);
    catalog[COUNT] = directory.count() as u8;
    let contents = payload.as_flattened_mut();
    let mut cursor = FIRST_ENTRY;
    let mut length = 0;
    for file in directory.files() {
        let name = file.name().as_bytes();
        let text = file.text();
        catalog[cursor] = name.len() as u8;
        catalog[cursor + 1..cursor + ENTRY_HEADER]
            .copy_from_slice(&(text.len() as u16).to_le_bytes());
        cursor += ENTRY_HEADER;
        catalog[cursor..cursor + name.len()].copy_from_slice(name);
        cursor += name.len();
        contents[length..length + text.len()].copy_from_slice(text);
        length += text.len();
    }
    catalog[PAYLOAD_CHECKSUM..FIRST_ENTRY]
        .copy_from_slice(&checksum(&contents[..length]).to_le_bytes());
    (seal(catalog), length)
}

fn entry(bytes: &[u8]) -> Option<((&str, usize), &[u8])> {
    let (head, tail) = bytes.split_first_chunk::<ENTRY_HEADER>()?;
    let length = usize::from(u16::from_le_bytes([head[1], head[2]]));
    if !(1..=MAX_SAVED_FILE_TEXT).contains(&length) {
        return None;
    }
    let (name, rest) = tail.split_at_checked(usize::from(head[0]))?;
    let name = core::str::from_utf8(name)
        .ok()
        .filter(|name| valid_name(name))?;
    Some(((name, length), rest))
}
