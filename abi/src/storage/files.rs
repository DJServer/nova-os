use crate::ramfs::{MAX_NAME, valid_name};

use super::{
    CHECKSUM_OFFSET, InvalidRecord, MAX_TEXT, Sector, latest_record, printable, record_generation,
    record_sector, seal,
};

pub const MAX_FILES: usize = 4;
pub const DIRECTORY_SECTORS: [u32; 2] = [3, 4];
const LEGACY_MAGIC: &[u8; 8] = b"NOVA-FS1";
const MAGIC: &[u8; 8] = b"NOVA-FS2";
const FIRST_ENTRY: usize = 17;
const LEGACY_ENTRY_BYTES: usize = 2 + MAX_NAME + MAX_TEXT;
const ENTRY_HEADER_BYTES: usize = 3;
pub const MAX_FILE_TEXT: usize = CHECKSUM_OFFSET - FIRST_ENTRY - ENTRY_HEADER_BYTES - 1;
const _: () = assert!(FIRST_ENTRY + MAX_FILES * LEGACY_ENTRY_BYTES <= CHECKSUM_OFFSET);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    InvalidName,
    InvalidText,
    TooLong,
    Full,
    Missing,
    Exists,
}

#[derive(Clone, Copy)]
pub struct File {
    name: [u8; MAX_NAME],
    text: [u8; MAX_FILE_TEXT],
    name_length: u8,
    text_length: u16,
}

impl File {
    fn new(name: &str, text: &[u8]) -> Result<Self, FileError> {
        if !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        if text.len() > MAX_FILE_TEXT {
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
        let mut file = Self {
            name: [0; MAX_NAME],
            text: [0; MAX_FILE_TEXT],
            name_length: name.len() as u8,
            text_length: text.len() as u16,
        };
        file.name[..name.len()].copy_from_slice(name.as_bytes());
        file.text[..text.len()].copy_from_slice(text);
        Ok(file)
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.name_length)])
            .expect("validated file name")
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..usize::from(self.text_length)]
    }

    fn packed_size(&self) -> usize {
        ENTRY_HEADER_BYTES + usize::from(self.name_length) + usize::from(self.text_length)
    }
}

#[derive(Default)]
pub struct Directory {
    files: [Option<File>; MAX_FILES],
}

impl Directory {
    pub const fn new() -> Self {
        Self {
            files: [None; MAX_FILES],
        }
    }

    pub fn count(&self) -> usize {
        self.files.iter().flatten().count()
    }

    pub fn file(&self, index: usize) -> Option<&File> {
        self.files.get(index)?.as_ref()
    }

    pub fn find(&self, name: &str) -> Option<&File> {
        self.file(self.index_of(name)?)
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.files
            .iter()
            .position(|file| file.as_ref().is_some_and(|file| file.name() == name))
    }

    pub fn write(&mut self, name: &str, text: &[u8]) -> Result<(), FileError> {
        let file = File::new(name, text)?;
        let index = self
            .index_of(name)
            .or_else(|| self.files.iter().position(Option::is_none))
            .ok_or(FileError::Full)?;
        self.replace(index, file)
    }

    pub fn append(&mut self, name: &str, line: &[u8]) -> Result<(), FileError> {
        let index = self.index_of(name).ok_or(FileError::Missing)?;
        let mut file = *self.file(index).expect("matched file");
        if line.is_empty() || !line.iter().copied().all(printable) {
            return Err(FileError::InvalidText);
        }
        let end = file.text().len();
        if line.len() >= MAX_FILE_TEXT - end {
            return Err(FileError::TooLong);
        }
        let length = end + 1 + line.len();
        file.text[end] = b'\n';
        file.text[end + 1..length].copy_from_slice(line);
        file.text_length = length as u16;
        self.replace(index, file)
    }

    fn replace(&mut self, index: usize, file: File) -> Result<(), FileError> {
        let other_bytes: usize = self
            .files
            .iter()
            .enumerate()
            .filter(|(slot, _)| *slot != index)
            .filter_map(|(_, entry)| entry.as_ref())
            .map(File::packed_size)
            .sum();
        if FIRST_ENTRY + other_bytes + file.packed_size() > CHECKSUM_OFFSET {
            return Err(FileError::Full);
        }
        self.files[index] = Some(file);
        Ok(())
    }

    pub fn rename(&mut self, name: &str, replacement: &str) -> Result<(), FileError> {
        if !valid_name(name) || !valid_name(replacement) {
            return Err(FileError::InvalidName);
        }
        let index = self.index_of(name).ok_or(FileError::Missing)?;
        if name == replacement {
            return Ok(());
        }
        if self.find(replacement).is_some() {
            return Err(FileError::Exists);
        }
        let mut file = *self.file(index).expect("matched file");
        file.name.fill(0);
        file.name[..replacement.len()].copy_from_slice(replacement.as_bytes());
        file.name_length = replacement.len() as u8;
        self.replace(index, file)
    }

    pub fn remove(&mut self, name: &str) -> Result<(), FileError> {
        let index = self.index_of(name).ok_or(FileError::Missing)?;
        self.files[index..].rotate_left(1);
        self.files[MAX_FILES - 1] = None;
        Ok(())
    }

    pub fn encode(&self, generation: u64) -> Result<Sector, InvalidRecord> {
        if generation == 0 {
            return Err(InvalidRecord);
        }
        let mut sector = record_sector(MAGIC, generation);
        sector[16] = self.count() as u8;
        let mut offset = FIRST_ENTRY;
        for file in self.files.iter().flatten() {
            let name_start = offset + ENTRY_HEADER_BYTES;
            let text_start = name_start + file.name().len();
            let end = offset + file.packed_size();
            sector[offset] = file.name_length;
            sector[offset + 1..name_start].copy_from_slice(&file.text_length.to_le_bytes());
            sector[name_start..text_start].copy_from_slice(file.name().as_bytes());
            sector[text_start..end].copy_from_slice(file.text());
            offset = end;
        }
        Ok(seal(sector))
    }

    fn decode(sector: &Sector) -> Option<(u64, Self)> {
        if sector.starts_with(LEGACY_MAGIC) {
            return Self::decode_legacy(sector);
        }
        let generation = record_generation(sector, MAGIC)?;
        let count = usize::from(sector[16]);
        if count > MAX_FILES {
            return None;
        }
        let mut directory = Self::new();
        let mut entries = &sector[FIRST_ENTRY..CHECKSUM_OFFSET];
        for index in 0..count {
            let (header, tail) = entries.split_at_checked(ENTRY_HEADER_BYTES)?;
            let name_length = usize::from(header[0]);
            let text_length = usize::from(u16::from_le_bytes([header[1], header[2]]));
            let (name, tail) = tail.split_at_checked(name_length)?;
            let (text, tail) = tail.split_at_checked(text_length)?;
            directory.add_decoded(index, name, text)?;
            entries = tail;
        }
        Some((generation, directory))
    }

    fn decode_legacy(sector: &Sector) -> Option<(u64, Self)> {
        let generation = record_generation(sector, LEGACY_MAGIC)?;
        let count = usize::from(sector[16]);
        if count > MAX_FILES {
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
            let name = &sector[offset + 2..offset + 2 + name_length];
            let start = offset + 2 + MAX_NAME;
            let text = &sector[start..start + text_length];
            if !text.iter().copied().all(printable) {
                return None;
            }
            directory.add_decoded(index, name, text)?;
        }
        Some((generation, directory))
    }

    fn add_decoded(&mut self, index: usize, name: &[u8], text: &[u8]) -> Option<()> {
        let name = core::str::from_utf8(name).ok()?;
        if self.find(name).is_some() {
            return None;
        }
        self.files[index] = Some(File::new(name, text).ok()?);
        Some(())
    }
}

pub fn latest_directory(
    sectors: &[Sector; 2],
) -> Result<Option<(usize, u64, Directory)>, InvalidRecord> {
    latest_record(sectors, Directory::decode)
}
