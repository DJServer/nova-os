use core::ops::Range;

use crate::ramfs::{MAX_NAME, valid_name};

use super::{
    CHECKSUM_OFFSET, InvalidRecord, MAX_TEXT, SECTOR_BYTES, Sector, checksum, printable,
    record_generation,
};

pub const MAX_FILES: usize = 16;
pub const LEGACY_DIRECTORY_SECTORS: [u32; 2] = [3, 4];
pub const DIRECTORY_SLOT_SECTORS: usize = 4;
pub const DIRECTORY_SECTORS: [[u32; DIRECTORY_SLOT_SECTORS]; 2] = [[5, 6, 7, 8], [9, 10, 11, 12]];
// Maximum size of the legacy whole-file task packet and FS1–FS3 files.
pub const MAX_FILE_TEXT: usize = 1536;
pub const MAX_SAVED_FILE_TEXT: usize = 4096;
pub(super) const SAVED_PACKED_BYTES: usize = 12 * SECTOR_BYTES;
pub const MAX_FILE_READ_CHUNK: usize = 256;
pub const MAX_FILE_WRITE_CHUNK: usize = 256;
pub type DirectorySnapshot = [Sector; DIRECTORY_SLOT_SECTORS];

const LEGACY_FIXED_MAGIC: &[u8; 8] = b"NOVA-FS1";
const LEGACY_PACKED_MAGIC: &[u8; 8] = b"NOVA-FS2";
const MAGIC: &[u8; 8] = b"NOVA-FS3";
const LEGACY_MAX_FILES: usize = 4;
const FIRST_ENTRY: usize = 17;
const LEGACY_ENTRY_BYTES: usize = 2 + MAX_NAME + MAX_TEXT;
const ENTRY_HEADER_BYTES: usize = 3;
const SNAPSHOT_BYTES: usize = DIRECTORY_SLOT_SECTORS * SECTOR_BYTES;
const SNAPSHOT_CHECKSUM: usize = SNAPSHOT_BYTES - size_of::<u32>();
const PACKED_BYTES: usize = SNAPSHOT_CHECKSUM - FIRST_ENTRY;
const _: () = assert!(FIRST_ENTRY + LEGACY_MAX_FILES * LEGACY_ENTRY_BYTES <= CHECKSUM_OFFSET);
const _: () = assert!(MAX_FILE_TEXT + MAX_NAME + ENTRY_HEADER_BYTES <= PACKED_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    InvalidName,
    InvalidText,
    TooLong,
    Full,
    Missing,
    Exists,
    InvalidOffset,
}

pub struct File<'a> {
    name: &'a str,
    text: &'a [u8],
}

impl<'a> File<'a> {
    pub fn name(&self) -> &'a str {
        self.name
    }

    pub fn text(&self) -> &'a [u8] {
        self.text
    }

    pub fn read_at(&self, offset: u64, capacity: usize) -> &'a [u8] {
        let start = offset.min(self.text.len() as u64) as usize;
        let remaining = &self.text[start..];
        &remaining[..remaining.len().min(capacity)]
    }

    fn packed_size(&self) -> usize {
        ENTRY_HEADER_BYTES + self.name.len() + self.text.len()
    }
}

pub type Directory = PackedDirectory<PACKED_BYTES>;
pub type SavedDirectory = PackedDirectory<SAVED_PACKED_BYTES>;

pub struct PackedDirectory<const CAPACITY: usize> {
    bytes: [u8; CAPACITY],
    length: usize,
    count: usize,
}

impl<const CAPACITY: usize> Default for PackedDirectory<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAPACITY: usize> PackedDirectory<CAPACITY> {
    const TEXT_LIMIT: usize = if CAPACITY == PACKED_BYTES {
        MAX_FILE_TEXT
    } else {
        MAX_SAVED_FILE_TEXT
    };

    pub const fn new() -> Self {
        Self {
            bytes: [0; CAPACITY],
            length: 0,
            count: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn files(&self) -> impl Iterator<Item = File<'_>> {
        let mut remaining = &self.bytes[..self.length];
        core::iter::from_fn(move || {
            let (file, rest) = split_entry(remaining)?;
            remaining = rest;
            Some(file)
        })
    }

    pub fn file(&self, index: usize) -> Option<File<'_>> {
        self.files().nth(index)
    }

    pub fn find(&self, name: &str) -> Option<File<'_>> {
        self.files().find(|file| file.name() == name)
    }

    fn range(&self, name: &str) -> Option<Range<usize>> {
        let mut offset = 0;
        for file in self.files() {
            let end = offset + file.packed_size();
            if file.name() == name {
                return Some(offset..end);
            }
            offset = end;
        }
        None
    }

    pub fn write(&mut self, name: &str, text: &[u8]) -> Result<(), FileError> {
        if !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        validate_text(text, Self::TEXT_LIMIT)?;
        if let Some(range) = self.range(name) {
            self.replace(range, name, text)
        } else {
            if self.count == MAX_FILES {
                return Err(FileError::Full);
            }
            self.replace(self.length..self.length, name, text)?;
            self.count += 1;
            Ok(())
        }
    }

    pub fn write_at(&mut self, name: &str, offset: u64, data: &[u8]) -> Result<(), FileError> {
        validate_text(data, Self::TEXT_LIMIT)?;
        let range = self.range(name).ok_or(FileError::Missing)?;
        let text = split_entry(&self.bytes[range.clone()])
            .expect("validated entry")
            .0
            .text();
        if offset > text.len() as u64 {
            return Err(FileError::InvalidOffset);
        }
        let start = offset as usize;
        let end = start + data.len();
        if end > Self::TEXT_LIMIT {
            return Err(FileError::TooLong);
        }

        let mut updated = [0; MAX_SAVED_FILE_TEXT];
        updated[..text.len()].copy_from_slice(text);
        updated[start..end].copy_from_slice(data);
        self.replace(range, name, &updated[..text.len().max(end)])
    }

    pub fn append(&mut self, name: &str, line: &[u8]) -> Result<(), FileError> {
        let range = self.range(name).ok_or(FileError::Missing)?;
        if line.is_empty() || !line.iter().copied().all(printable) {
            return Err(FileError::InvalidText);
        }
        let text = split_entry(&self.bytes[range.clone()])
            .expect("validated entry")
            .0
            .text();
        if line.len() >= Self::TEXT_LIMIT - text.len() {
            return Err(FileError::TooLong);
        }
        let length = text.len() + 1 + line.len();
        let mut updated = [0; MAX_SAVED_FILE_TEXT];
        updated[..text.len()].copy_from_slice(text);
        updated[text.len()] = b'\n';
        updated[text.len() + 1..length].copy_from_slice(line);
        self.replace(range, name, &updated[..length])
    }

    pub fn rename(&mut self, name: &str, replacement: &str) -> Result<(), FileError> {
        if !valid_name(name) || !valid_name(replacement) {
            return Err(FileError::InvalidName);
        }
        let range = self.range(name).ok_or(FileError::Missing)?;
        if name == replacement {
            return Ok(());
        }
        if self.find(replacement).is_some() {
            return Err(FileError::Exists);
        }
        let text = split_entry(&self.bytes[range.clone()])
            .expect("validated entry")
            .0
            .text();
        let mut saved = [0; MAX_SAVED_FILE_TEXT];
        let length = text.len();
        saved[..length].copy_from_slice(text);
        self.replace(range, replacement, &saved[..length])
    }

    pub fn remove(&mut self, name: &str) -> Result<(), FileError> {
        let range = self.range(name).ok_or(FileError::Missing)?;
        self.bytes.copy_within(range.end..self.length, range.start);
        self.length -= range.len();
        self.count -= 1;
        Ok(())
    }

    fn replace(&mut self, range: Range<usize>, name: &str, text: &[u8]) -> Result<(), FileError> {
        let size = ENTRY_HEADER_BYTES + name.len() + text.len();
        let length = self.length - range.len() + size;
        if length > CAPACITY {
            return Err(FileError::Full);
        }
        self.bytes
            .copy_within(range.end..self.length, range.start + size);
        let entry = &mut self.bytes[range.start..range.start + size];
        entry[0] = name.len() as u8;
        entry[1..ENTRY_HEADER_BYTES].copy_from_slice(&(text.len() as u16).to_le_bytes());
        let name_end = ENTRY_HEADER_BYTES + name.len();
        entry[ENTRY_HEADER_BYTES..name_end].copy_from_slice(name.as_bytes());
        entry[name_end..].copy_from_slice(text);
        self.length = length;
        Ok(())
    }
}

impl Directory {
    pub fn encode(&self, generation: u64) -> Result<DirectorySnapshot, InvalidRecord> {
        if generation == 0 {
            return Err(InvalidRecord);
        }
        let mut bytes = [0; SNAPSHOT_BYTES];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8..16].copy_from_slice(&generation.to_le_bytes());
        bytes[16] = self.count as u8;
        bytes[FIRST_ENTRY..FIRST_ENTRY + self.length].copy_from_slice(&self.bytes[..self.length]);
        let digest = checksum(&bytes[..SNAPSHOT_CHECKSUM]);
        bytes[SNAPSHOT_CHECKSUM..].copy_from_slice(&digest.to_le_bytes());
        Ok(bytes
            .as_chunks::<SECTOR_BYTES>()
            .0
            .try_into()
            .expect("snapshot sectors"))
    }

    fn decode(snapshot: &DirectorySnapshot) -> Option<(u64, Self)> {
        let bytes = snapshot.as_flattened();
        if !bytes.starts_with(MAGIC) {
            return None;
        }
        let generation = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        let expected = u32::from_le_bytes(bytes[SNAPSHOT_CHECKSUM..].try_into().ok()?);
        if generation == 0 || checksum(&bytes[..SNAPSHOT_CHECKSUM]) != expected {
            return None;
        }
        Self::decode_packed(
            usize::from(bytes[16]),
            &bytes[FIRST_ENTRY..SNAPSHOT_CHECKSUM],
            MAX_FILES,
        )
        .map(|directory| (generation, directory))
    }

    fn decode_legacy(sector: &Sector) -> Option<(u64, Self)> {
        if let Some(generation) = record_generation(sector, LEGACY_PACKED_MAGIC) {
            return Self::decode_packed(
                usize::from(sector[16]),
                &sector[FIRST_ENTRY..CHECKSUM_OFFSET],
                LEGACY_MAX_FILES,
            )
            .map(|directory| (generation, directory));
        }
        let generation = record_generation(sector, LEGACY_FIXED_MAGIC)?;
        let count = usize::from(sector[16]);
        if count > LEGACY_MAX_FILES {
            return None;
        }
        let mut directory = Self::new();
        for index in 0..count {
            let offset = FIRST_ENTRY + index * LEGACY_ENTRY_BYTES;
            let name_length = usize::from(sector[offset]);
            let text_length = usize::from(sector[offset + 1]);
            if name_length > MAX_NAME || text_length > MAX_TEXT {
                return None;
            }
            let name = core::str::from_utf8(&sector[offset + 2..offset + 2 + name_length]).ok()?;
            let start = offset + 2 + MAX_NAME;
            let text = &sector[start..start + text_length];
            if directory.find(name).is_some() || !text.iter().copied().all(printable) {
                return None;
            }
            directory.write(name, text).ok()?;
        }
        Some((generation, directory))
    }

    fn decode_packed(count: usize, bytes: &[u8], limit: usize) -> Option<Self> {
        if count > limit {
            return None;
        }
        let mut directory = Self::new();
        let mut remaining = bytes;
        for _ in 0..count {
            let (file, rest) = split_entry(remaining)?;
            if directory.find(file.name()).is_some() {
                return None;
            }
            directory.write(file.name(), file.text()).ok()?;
            remaining = rest;
        }
        Some(directory)
    }
}

fn split_entry(bytes: &[u8]) -> Option<(File<'_>, &[u8])> {
    let (header, tail) = bytes.split_first_chunk::<ENTRY_HEADER_BYTES>()?;
    let length = usize::from(u16::from_le_bytes([header[1], header[2]]));
    let (name, tail) = tail.split_at_checked(usize::from(header[0]))?;
    let name = core::str::from_utf8(name).ok()?;
    let (text, rest) = tail.split_at_checked(length)?;
    Some((File { name, text }, rest))
}

fn validate_text(text: &[u8], limit: usize) -> Result<(), FileError> {
    if text.len() > limit {
        return Err(FileError::TooLong);
    }
    if text.is_empty()
        || !text
            .iter()
            .copied()
            .all(|byte| printable(byte) || byte == b'\n')
    {
        return Err(FileError::InvalidText);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectorySlot {
    Legacy(usize),
    Wide(usize),
}

pub fn latest_directory(
    legacy: &[Sector; 2],
    wide: &[DirectorySnapshot; 2],
) -> Result<Option<(DirectorySlot, u64, Directory)>, InvalidRecord> {
    let old = legacy.iter().enumerate().filter_map(|(index, sector)| {
        let (generation, directory) = Directory::decode_legacy(sector)?;
        Some((DirectorySlot::Legacy(index), generation, directory))
    });
    let new = wide.iter().enumerate().filter_map(|(index, snapshot)| {
        let (generation, directory) = Directory::decode(snapshot)?;
        Some((DirectorySlot::Wide(index), generation, directory))
    });
    if let Some(record) = old.chain(new).max_by_key(|(_, generation, _)| *generation) {
        return Ok(Some(record));
    }
    if legacy.as_flattened().iter().all(|&byte| byte == 0)
        && wide
            .iter()
            .all(|slot| slot.as_flattened().iter().all(|&byte| byte == 0))
    {
        Ok(None)
    } else {
        Err(InvalidRecord)
    }
}
