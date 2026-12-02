use crate::ramfs::{MAX_NAME, valid_name};

use super::{
    CHECKSUM_OFFSET, InvalidRecord, MAX_TEXT, Sector, latest_record, printable, record_generation,
    record_sector, seal,
};

pub const MAX_FILES: usize = 4;
pub const DIRECTORY_SECTORS: [u32; 2] = [3, 4];
const MAGIC: &[u8; 8] = b"NOVA-FS1";
const FIRST_ENTRY: usize = 17;
const ENTRY_BYTES: usize = 2 + MAX_NAME + MAX_TEXT;
const _: () = assert!(FIRST_ENTRY + MAX_FILES * ENTRY_BYTES <= CHECKSUM_OFFSET);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    InvalidName,
    InvalidText,
    Full,
    Missing,
}

#[derive(Clone, Copy)]
pub struct File {
    name: [u8; MAX_NAME],
    text: [u8; MAX_TEXT],
    name_length: u8,
    text_length: u8,
}

impl File {
    fn new(name: &str, text: &[u8]) -> Result<Self, FileError> {
        if !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        if !(1..=MAX_TEXT).contains(&text.len()) || !text.iter().copied().all(printable) {
            return Err(FileError::InvalidText);
        }
        let mut file = Self {
            name: [0; MAX_NAME],
            text: [0; MAX_TEXT],
            name_length: name.len() as u8,
            text_length: text.len() as u8,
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
        self.files[index] = Some(file);
        Ok(())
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
        for (index, file) in self.files.iter().flatten().enumerate() {
            let offset = FIRST_ENTRY + index * ENTRY_BYTES;
            sector[offset] = file.name_length;
            sector[offset + 1] = file.text_length;
            sector[offset + 2..offset + 2 + MAX_NAME].copy_from_slice(&file.name);
            sector[offset + 2 + MAX_NAME..offset + ENTRY_BYTES].copy_from_slice(&file.text);
        }
        Ok(seal(sector))
    }

    fn decode(sector: &Sector) -> Option<(u64, Self)> {
        let generation = record_generation(sector, MAGIC)?;
        let count = usize::from(sector[16]);
        if count > MAX_FILES {
            return None;
        }
        let mut directory = Self::default();
        for index in 0..count {
            let offset = FIRST_ENTRY + index * ENTRY_BYTES;
            let name_length = usize::from(sector[offset]);
            let text_length = usize::from(sector[offset + 1]);
            if name_length > MAX_NAME || text_length > MAX_TEXT {
                return None;
            }
            let name = core::str::from_utf8(&sector[offset + 2..offset + 2 + name_length]).ok()?;
            let start = offset + 2 + MAX_NAME;
            let text = &sector[start..start + text_length];
            if directory.find(name).is_some() {
                return None;
            }
            directory.files[index] = Some(File::new(name, text).ok()?);
        }
        Some((generation, directory))
    }
}

pub fn latest_directory(
    sectors: &[Sector; 2],
) -> Result<Option<(usize, u64, Directory)>, InvalidRecord> {
    latest_record(sectors, Directory::decode)
}
