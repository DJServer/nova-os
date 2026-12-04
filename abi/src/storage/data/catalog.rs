use crate::ramfs::{MAX_NAME, valid_name};

use super::{BLOCKS_PER_MAP, DATA_START, Error, MAPS, SECTOR_BYTES, SECTORS, Sector};

pub(super) const RECORDS: usize = 64;
const RECORD_BYTES: usize = 128;
const RECORDS_PER_SECTOR: usize = SECTOR_BYTES / RECORD_BYTES;
pub(super) const ENTRY_SECTORS: usize = RECORDS / RECORDS_PER_SECTOR;
pub(super) const BITMAP_SECTORS: usize = SECTORS as usize / (8 * SECTOR_BYTES);
pub(super) const SECTORS_PER_CATALOG: usize = ENTRY_SECTORS + BITMAP_SECTORS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Directory,
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub id: u64,
    pub parent: u64,
    pub kind: Kind,
    pub len: usize,
    pub maps: [u16; MAPS],
    name: [u8; MAX_NAME],
    name_len: usize,
}

impl Entry {
    pub fn new(id: u64, parent: u64, name: &str, kind: Kind) -> Self {
        let mut entry = Self {
            id,
            parent,
            kind,
            len: 0,
            maps: [0; MAPS],
            name: [0; MAX_NAME],
            name_len: 0,
        };
        entry.set_name(name);
        entry
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).expect("validated storage name")
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = [0; MAX_NAME];
        self.name[..name.len()].copy_from_slice(name.as_bytes());
        self.name_len = name.len();
    }

    pub fn extent_count(&self) -> usize {
        self.len.div_ceil(SECTOR_BYTES)
    }

    fn encode(self, bytes: &mut [u8; RECORD_BYTES]) {
        bytes[..8].copy_from_slice(&self.id.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.parent.to_le_bytes());
        bytes[16..20].copy_from_slice(&(self.len as u32).to_le_bytes());
        bytes[20] = match self.kind {
            Kind::File => 1,
            Kind::Directory => 2,
        };
        bytes[21] = self.name_len as u8;
        bytes[22..46].copy_from_slice(&self.name);
        for (&sector, encoded) in self.maps.iter().zip(bytes[46..].as_chunks_mut::<2>().0) {
            *encoded = sector.to_le_bytes();
        }
    }

    fn decode(bytes: &[u8; RECORD_BYTES]) -> Result<Option<Self>, Error> {
        if *bytes == [0; RECORD_BYTES] {
            return Ok(None);
        }
        let kind = match bytes[20] {
            1 => Kind::File,
            2 => Kind::Directory,
            _ => return Err(Error::Invalid),
        };
        let name = bytes
            .get(22..22 + usize::from(bytes[21]))
            .ok_or(Error::Invalid)?;
        let name = core::str::from_utf8(name).map_err(|_| Error::Invalid)?;
        if !valid_name(name) {
            return Err(Error::Invalid);
        }
        let id = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let parent = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let mut entry = Self::new(id, parent, name, kind);
        entry.len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
        if id == 0
            || entry.len > super::MAX_FILE_BYTES
            || (kind == Kind::Directory && entry.len != 0)
        {
            return Err(Error::Invalid);
        }
        for (sector, &encoded) in entry.maps.iter_mut().zip(bytes[46..].as_chunks::<2>().0) {
            *sector = u16::from_le_bytes(encoded);
        }
        let used = entry.extent_count().div_ceil(BLOCKS_PER_MAP);
        if entry.maps[..used].iter().any(|&sector| !is_data(sector))
            || entry.maps[used..].iter().any(|&sector| sector != 0)
        {
            return Err(Error::Invalid);
        }
        let mut canonical = [0; RECORD_BYTES];
        entry.encode(&mut canonical);
        if &canonical != bytes {
            return Err(Error::Invalid);
        }
        Ok(Some(entry))
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct Bitmap([Sector; BITMAP_SECTORS]);

impl Bitmap {
    pub fn empty() -> Self {
        Self([[0; SECTOR_BYTES]; BITMAP_SECTORS])
    }

    pub fn marked(&self, sector: u16) -> bool {
        let bit = usize::from(sector);
        self.0[bit / (8 * SECTOR_BYTES)][(bit / 8) % SECTOR_BYTES] & (1 << (bit % 8)) != 0
    }

    pub fn set(&mut self, sector: u16, allocated: bool) {
        let bit = usize::from(sector);
        let byte = &mut self.0[bit / (8 * SECTOR_BYTES)][(bit / 8) % SECTOR_BYTES];
        let mask = 1 << (bit % 8);
        if allocated {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }

    pub fn claim(&mut self, sector: u16) -> Result<(), Error> {
        if !is_data(sector) || self.marked(sector) {
            return Err(Error::Invalid);
        }
        self.set(sector, true);
        Ok(())
    }

    pub fn unused(&self) -> impl Iterator<Item = u16> + '_ {
        (DATA_START..SECTORS).filter(|&sector| !self.marked(sector))
    }
}

#[derive(Clone)]
pub(super) struct Catalog {
    pub records: [Option<Entry>; RECORDS],
    pub used: Bitmap,
    pub next_id: u64,
}

impl Catalog {
    pub fn empty() -> Self {
        Self {
            records: [None; RECORDS],
            used: Bitmap::empty(),
            next_id: 1,
        }
    }

    pub fn index(&self, id: u64) -> Result<usize, Error> {
        self.records
            .iter()
            .position(|entry| entry.is_some_and(|entry| entry.id == id))
            .ok_or(Error::NotFound)
    }

    pub fn entry(&self, id: u64) -> Result<Entry, Error> {
        Ok(self.records[self.index(id)?].expect("located entry"))
    }

    pub fn find(&self, parent: u64, name: &str) -> Option<Entry> {
        self.records
            .iter()
            .flatten()
            .find(|entry| entry.parent == parent && entry.name() == name)
            .copied()
    }

    pub fn directory(&self, id: u64) -> Result<(), Error> {
        if id != 0 && self.entry(id)?.kind != Kind::Directory {
            return Err(Error::NotDirectory);
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.next_id == 0 || (0..DATA_START).any(|sector| self.used.marked(sector)) {
            return Err(Error::Invalid);
        }
        for (index, record) in self.records.iter().enumerate() {
            let Some(entry) = record else { continue };
            if entry.id >= self.next_id
                || self.records[..index].iter().flatten().any(|other| {
                    other.id == entry.id
                        || (other.parent == entry.parent && other.name() == entry.name())
                })
                || entry
                    .maps
                    .iter()
                    .any(|&sector| sector != 0 && !self.used.marked(sector))
                || self
                    .ancestor(entry.parent, entry.id)
                    .map_err(|_| Error::Invalid)?
            {
                return Err(Error::Invalid);
            }
            let mut length = 5;
            let mut parent = Some(*entry);
            while let Some(node) = parent {
                length += 1 + node.name().len();
                if length > crate::vfs::MAX_PATH {
                    return Err(Error::Invalid);
                }
                parent = if node.parent == 0 {
                    None
                } else {
                    Some(self.entry(node.parent)?)
                };
            }
        }
        Ok(())
    }

    /// Walk to root through directory parents. The bound also rejects cycles
    /// that don't include the requested ancestor.
    pub fn ancestor(&self, mut parent: u64, id: u64) -> Result<bool, Error> {
        for _ in 0..=RECORDS {
            if parent == 0 {
                return Ok(false);
            }
            if parent == id {
                return Ok(true);
            }
            let node = self.entry(parent)?;
            if node.kind != Kind::Directory {
                return Err(Error::NotDirectory);
            }
            parent = node.parent;
        }
        Err(Error::Invalid)
    }

    pub fn encode_sector(&self, index: usize) -> Sector {
        if index >= ENTRY_SECTORS {
            return self.used.0[index - ENTRY_SECTORS];
        }
        let mut sector = [0; SECTOR_BYTES];
        let start = index * RECORDS_PER_SECTOR;
        let records = &self.records[start..start + RECORDS_PER_SECTOR];
        for (entry, bytes) in records.iter().zip(sector.as_chunks_mut::<RECORD_BYTES>().0) {
            if let Some(entry) = entry {
                entry.encode(bytes);
            }
        }
        sector
    }

    pub fn decode_sector(&mut self, index: usize, sector: Sector) -> Result<(), Error> {
        if index >= ENTRY_SECTORS {
            self.used.0[index - ENTRY_SECTORS] = sector;
        } else {
            let start = index * RECORDS_PER_SECTOR;
            for (entry, bytes) in self.records[start..start + RECORDS_PER_SECTOR]
                .iter_mut()
                .zip(sector.as_chunks::<RECORD_BYTES>().0)
            {
                *entry = Entry::decode(bytes)?;
            }
        }
        Ok(())
    }
}

pub(super) fn is_data(sector: u16) -> bool {
    (DATA_START..SECTORS).contains(&sector)
}
