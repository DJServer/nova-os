mod catalog;

pub use catalog::Kind;
use catalog::{Bitmap, Catalog, Entry, SECTORS_PER_CATALOG, is_data};

use super::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    checksum, checksum_extend, record_generation, record_sector, seal,
};
use crate::ramfs::valid_name;

const SECTORS: u16 = 32_768;
pub const IMAGE_BYTES: u64 = SECTORS as u64 * SECTOR_BYTES as u64;
pub const HEADER_SECTORS: [u32; 2] = [1, 2 + SECTORS_PER_CATALOG as u32];
const DATA_START: u16 = HEADER_SECTORS[1] as u16 + 1 + SECTORS_PER_CATALOG as u16;
const VOLUME_MAGIC: &[u8; 8] = b"NOVA-V01";
const ROOT_MAGIC: &[u8; 8] = b"NOVA-VRT";
const MAP_MAGIC: &[u8; 8] = b"NOVA-VMP";
const MAPS: usize = 16;
const BLOCKS_PER_MAP: usize = 63;
pub const MAX_FILE_BYTES: usize = MAPS * BLOCKS_PER_MAP * SECTOR_BYTES;
/// Maximum catalog entries in the data volume.
pub const MAX_ENTRIES: usize = catalog::RECORDS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Block(BlockError),
    Unformatted,
    Invalid,
    NotFound,
    NotDirectory,
    IsDirectory,
    InvalidName,
    InvalidOffset,
    Exists,
    NotEmpty,
    Full,
    TooLong,
    BufferTooSmall,
    /// The owner would pass a limit of its quota (ADR 0129). Only version 2
    /// keeps quotas.
    OverQuota,
    /// A guarantee does not fit, or a limit is below what the owner holds.
    Overcommit,
    /// A version-2 volume of an older revision, which is read but changed
    /// only after `vfs-migrate` (ADR 0129).
    OldRevision,
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Node {
    pub id: u64,
    pub kind: Kind,
    pub len: usize,
}

impl From<Entry> for Node {
    fn from(entry: Entry) -> Self {
        Self {
            id: entry.id,
            kind: entry.kind,
            len: entry.len,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Block {
    sector: u16,
    hash: u32,
}

type Map = [Block; BLOCKS_PER_MAP];

/// An opened single-writer volume. A failed publication requires a reopen so
/// the next operation can determine whether a new root actually reached disk.
pub struct Volume<D> {
    disk: D,
    slot: usize,
    generation: u64,
    current: Catalog,
}

impl<D: BlockDevice> Volume<D> {
    pub fn probe(disk: &mut D) -> Result<bool, Error> {
        Ok(is_header(&disk.read(0)?))
    }

    /// Initialize an empty device. The caller owns an unpublished image.
    pub fn format(mut disk: D) -> Result<Self, Error> {
        let _ = disk.read(u64::from(u32::from(SECTORS) - 1))?;
        disk.write(u64::from(HEADER_SECTORS[1]), &[0; SECTOR_BYTES])?;
        let current = Catalog::empty();
        publish(&mut disk, 0, 1, &current)?;
        disk.write(0, &volume_header())?;
        Ok(Self {
            disk,
            slot: 0,
            generation: 1,
            current,
        })
    }

    pub fn open(mut disk: D) -> Result<Self, Error> {
        if !Self::probe(&mut disk)? {
            return Err(Error::Unformatted);
        }
        let headers = [
            disk.read(u64::from(HEADER_SECTORS[0]))?,
            disk.read(u64::from(HEADER_SECTORS[1]))?,
        ];
        let generations = headers
            .each_ref()
            .map(|header| record_generation(header, ROOT_MAGIC));
        let order = if generations[0] >= generations[1] {
            [0, 1]
        } else {
            [1, 0]
        };
        for slot in order {
            if let Some(generation) = generations[slot] {
                match read_catalog(&mut disk, slot, &headers[slot]) {
                    Ok(catalog) => {
                        return Ok(Self {
                            disk,
                            slot,
                            generation,
                            current: catalog,
                        });
                    }
                    Err(Error::Invalid) => continue,
                    Err(other) => return Err(other),
                }
            }
        }
        Err(Error::Invalid)
    }

    pub fn lookup<'a>(&self, parts: impl IntoIterator<Item = &'a str>) -> Result<Node, Error> {
        let mut node = Node {
            id: 0,
            kind: Kind::Directory,
            len: 0,
        };
        for name in parts {
            if node.kind != Kind::Directory {
                return Err(Error::NotDirectory);
            }
            node = self
                .current
                .find(node.id, name)
                .ok_or(Error::NotFound)?
                .into();
        }
        Ok(node)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn into_disk(self) -> D {
        self.disk
    }

    /// The node with identity `id`; zero is the root directory.
    pub fn node(&self, id: u64) -> Result<Node, Error> {
        if id == 0 {
            return Ok(Node {
                id,
                kind: Kind::Directory,
                len: 0,
            });
        }
        self.current.entry(id).map(Node::from)
    }

    pub fn next(
        &self,
        parent: u64,
        after: u64,
        output: &mut [u8],
    ) -> Result<Option<(u64, usize)>, Error> {
        self.current.directory(parent)?;
        let Some(entry) = self
            .current
            .records
            .iter()
            .flatten()
            .filter(|entry| entry.parent == parent && entry.id > after)
            .min_by_key(|entry| entry.id)
        else {
            return Ok(None);
        };
        let name = entry.name().as_bytes();
        output
            .get_mut(..name.len())
            .ok_or(Error::BufferTooSmall)?
            .copy_from_slice(name);
        Ok(Some((entry.id, name.len())))
    }

    pub fn create(&mut self, parent: u64, name: &str, kind: Kind) -> Result<u64, Error> {
        self.check_path(parent, name, None)?;
        if self.current.find(parent, name).is_some() {
            return Err(Error::Exists);
        }
        let mut updated = self.current.clone();
        let entry = updated
            .records
            .iter_mut()
            .find(|entry| entry.is_none())
            .ok_or(Error::Full)?;
        let id = updated.next_id;
        updated.next_id = id.checked_add(1).ok_or(Error::Full)?;
        *entry = Some(Entry::new(id, parent, name, kind));
        let generation = self.begin()?;
        self.finish(generation, updated)?;
        Ok(id)
    }

    pub fn rename(&mut self, id: u64, parent: u64, name: &str) -> Result<(), Error> {
        let index = self.current.index(id)?;
        self.check_path(parent, name, Some(id))?;
        if let Some(existing) = self.current.find(parent, name) {
            return if existing.id == id {
                Ok(())
            } else {
                Err(Error::Exists)
            };
        }
        if self.current.ancestor(parent, id)? {
            return Err(Error::InvalidName);
        }
        let mut updated = self.current.clone();
        let entry = updated.records[index].as_mut().expect("located entry");
        entry.parent = parent;
        entry.set_name(name);
        let generation = self.begin()?;
        self.finish(generation, updated)
    }

    pub fn remove(&mut self, id: u64) -> Result<(), Error> {
        let mut updated = self.current.clone();
        self.remove_from(&mut updated, id)?;
        let generation = self.begin()?;
        self.finish(generation, updated)
    }

    fn remove_from(&mut self, updated: &mut Catalog, id: u64) -> Result<(), Error> {
        let index = updated.index(id)?;
        let entry = updated.records[index].expect("located entry");
        if updated
            .records
            .iter()
            .flatten()
            .any(|node| node.parent == id)
        {
            return Err(Error::NotEmpty);
        }
        for group in 0..entry.extent_count().div_ceil(BLOCKS_PER_MAP) {
            let map = read_map(&mut self.disk, &self.current.used, entry, group)?;
            for block in map.iter().take(group_blocks(entry, group)) {
                updated.used.set(block.sector, false);
            }
            updated.used.set(entry.maps[group], false);
        }
        updated.records[index] = None;
        Ok(())
    }

    pub fn free_nodes(&self) -> usize {
        self.current
            .records
            .iter()
            .filter(|entry| entry.is_none())
            .count()
    }

    pub fn free_blocks(&self) -> usize {
        self.current.used.unused().count()
    }

    pub fn blocks_for_file(length: usize) -> usize {
        let blocks = length.div_ceil(SECTOR_BYTES);
        blocks + blocks.div_ceil(BLOCKS_PER_MAP)
    }

    pub fn read_at(&mut self, id: u64, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        let entry = self.file(id)?;
        let offset = offset.min(entry.len as u64) as usize;
        let length = output.len().min(entry.len - offset);
        let mut copied = 0;
        let mut loaded_group = MAPS;
        let mut map = [Block::default(); BLOCKS_PER_MAP];
        while copied < length {
            let position = offset + copied;
            let block = position / SECTOR_BYTES;
            let group = block / BLOCKS_PER_MAP;
            if loaded_group != group {
                map = read_map(&mut self.disk, &self.current.used, entry, group)?;
                loaded_group = group;
            }
            let source = read_block(&mut self.disk, map[block % BLOCKS_PER_MAP])?;
            let start = position % SECTOR_BYTES;
            let count = (SECTOR_BYTES - start).min(length - copied);
            output[copied..copied + count].copy_from_slice(&source[start..start + count]);
            copied += count;
        }
        Ok(length)
    }

    /// Replace a range or extend at EOF. Sector data and its maps are written
    /// copy-on-write before the single catalog publication sector.
    pub fn write_at(&mut self, id: u64, offset: u64, input: &[u8]) -> Result<usize, Error> {
        self.write_and_remove(id, offset, input, &[])
    }

    /// Publish a range write and removal of other files under the same root.
    /// Allocate the new data only from the still-live catalog's free space.
    pub(crate) fn write_and_remove(
        &mut self,
        id: u64,
        offset: u64,
        input: &[u8],
        removed: &[u64],
    ) -> Result<usize, Error> {
        if removed.contains(&id) || (input.is_empty() && !removed.is_empty()) {
            return Err(Error::Invalid);
        }
        let entry = self.file(id)?;
        if offset > entry.len as u64 {
            return Err(Error::InvalidOffset);
        }
        let start = offset as usize;
        let end = start
            .checked_add(input.len())
            .filter(|&end| end <= MAX_FILE_BYTES)
            .ok_or(Error::TooLong)?;
        if input.is_empty() {
            return Ok(0);
        }
        let first = start / SECTOR_BYTES;
        let last = (end - 1) / SECTOR_BYTES;
        let groups = (first / BLOCKS_PER_MAP)..=(last / BLOCKS_PER_MAP);
        let needed = last - first + 1 + groups.clone().count();
        if self.current.used.unused().nth(needed - 1).is_none() {
            return Err(Error::Full);
        }
        let mut updated = self.current.clone();
        for &retired in removed {
            self.file(retired)?;
            self.remove_from(&mut updated, retired)?;
        }
        let mut updated_entry = entry;
        updated_entry.len = entry.len.max(end);
        let generation = self.begin()?;
        {
            let mut free = self.current.used.unused();
            for group in groups {
                let mut map = read_map(&mut self.disk, &self.current.used, entry, group)?;
                let base = group * BLOCKS_PER_MAP;
                let blocks = first.max(base)..=last.min(base + BLOCKS_PER_MAP - 1);
                for block in blocks {
                    let block_start = block * SECTOR_BYTES;
                    let begin = start.max(block_start);
                    let end = end.min(block_start + SECTOR_BYTES);
                    let old = &mut map[block - base];
                    let mut bytes = if old.sector == 0
                        || (begin == block_start && end == block_start + SECTOR_BYTES)
                    {
                        [0; SECTOR_BYTES]
                    } else {
                        read_block(&mut self.disk, *old)?
                    };
                    bytes[begin - block_start..end - block_start]
                        .copy_from_slice(&input[begin - start..end - start]);
                    let sector = free.next().expect("preflighted free data sector");
                    self.disk.write(u64::from(u32::from(sector)), &bytes)?;
                    if old.sector != 0 {
                        updated.used.set(old.sector, false);
                    }
                    updated.used.set(sector, true);
                    *old = Block {
                        sector,
                        hash: checksum(&bytes),
                    };
                }
                let sector = free.next().expect("preflighted free map sector");
                self.disk.write(
                    u64::from(u32::from(sector)),
                    &encode_map(entry.id, group, &map),
                )?;
                let previous = entry.maps[group];
                if previous != 0 {
                    updated.used.set(previous, false);
                }
                updated.used.set(sector, true);
                updated_entry.maps[group] = sector;
            }
        }
        updated.records[self.current.index(id)?] = Some(updated_entry);
        self.finish(generation, updated)?;
        Ok(input.len())
    }

    fn check_path(&self, parent: u64, name: &str, moved: Option<u64>) -> Result<(), Error> {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        self.current.directory(parent)?;
        let path_budget = crate::vfs::MAX_PATH - "/data".len();
        let total = self.path_len(parent, 0)? + 1 + name.len();
        if total > path_budget {
            return Err(Error::InvalidName);
        }
        if let Some(id) = moved {
            for entry in self.current.records.iter().flatten() {
                if self.current.ancestor(entry.parent, id)?
                    && total + self.path_len(entry.id, id)? > path_budget
                {
                    return Err(Error::InvalidName);
                }
            }
        }
        Ok(())
    }

    fn path_len(&self, mut id: u64, root: u64) -> Result<usize, Error> {
        let mut length = 0;
        while id != root {
            let entry = self.current.entry(id)?;
            length += 1 + entry.name().len();
            id = entry.parent;
        }
        Ok(length)
    }

    fn file(&self, id: u64) -> Result<Entry, Error> {
        if id == 0 {
            return Err(Error::IsDirectory);
        }
        let entry = self.current.entry(id)?;
        if entry.kind != Kind::File {
            return Err(Error::IsDirectory);
        }
        Ok(entry)
    }

    fn begin(&mut self) -> Result<u64, Error> {
        if self.generation == 0 || self.generation == u64::MAX {
            return Err(Error::Invalid);
        }
        let generation = core::mem::take(&mut self.generation) + 1;
        self.disk
            .write(u64::from(HEADER_SECTORS[1 - self.slot]), &[0; SECTOR_BYTES])?;
        Ok(generation)
    }

    fn finish(&mut self, generation: u64, catalog: Catalog) -> Result<(), Error> {
        let slot = 1 - self.slot;
        publish(&mut self.disk, slot, generation, &catalog)?;
        self.generation = generation;
        self.slot = slot;
        self.current = catalog;
        Ok(())
    }
}

pub fn is_header(sector: &Sector) -> bool {
    *sector == volume_header()
}

fn volume_header() -> Sector {
    let mut header = record_sector(VOLUME_MAGIC, 1);
    header[16..18].copy_from_slice(&SECTORS.to_le_bytes());
    seal(header)
}

fn publish<D: BlockDevice>(
    disk: &mut D,
    slot: usize,
    generation: u64,
    catalog: &Catalog,
) -> Result<(), Error> {
    let start = HEADER_SECTORS[slot];
    let mut hash = checksum(&[]);
    for index in 0..SECTORS_PER_CATALOG {
        let sector = catalog.encode_sector(index);
        hash = checksum_extend(hash, &sector);
        disk.write(u64::from(start + 1 + index as u32), &sector)?;
    }
    let mut header = record_sector(ROOT_MAGIC, generation);
    header[16..24].copy_from_slice(&catalog.next_id.to_le_bytes());
    header[24..28].copy_from_slice(&hash.to_le_bytes());
    Ok(disk.write(u64::from(start), &seal(header))?)
}

fn read_catalog<D: BlockDevice>(
    disk: &mut D,
    slot: usize,
    header: &Sector,
) -> Result<Catalog, Error> {
    let mut catalog = Catalog::empty();
    catalog.next_id = u64::from_le_bytes(header[16..24].try_into().unwrap());
    let mut hash = checksum(&[]);
    for index in 0..SECTORS_PER_CATALOG {
        let sector = disk.read(u64::from(HEADER_SECTORS[slot] + 1 + index as u32))?;
        hash = checksum_extend(hash, &sector);
        catalog.decode_sector(index, sector)?;
    }
    if hash.to_le_bytes() != header[24..28] {
        return Err(Error::Invalid);
    }
    catalog.validate()?;
    let mut actual = Bitmap::empty();
    for &entry in catalog.records.iter().flatten() {
        for group in 0..entry.extent_count().div_ceil(BLOCKS_PER_MAP) {
            actual.claim(entry.maps[group])?;
            let map = read_map(disk, &catalog.used, entry, group)?;
            for block in map.iter().take(group_blocks(entry, group)) {
                actual.claim(block.sector)?;
            }
        }
    }
    if actual != catalog.used {
        return Err(Error::Invalid);
    }
    Ok(catalog)
}

fn group_blocks(entry: Entry, group: usize) -> usize {
    entry
        .extent_count()
        .saturating_sub(group * BLOCKS_PER_MAP)
        .min(BLOCKS_PER_MAP)
}

fn encode_map(id: u64, group: usize, map: &Map) -> Sector {
    let mut sector = record_sector(MAP_MAGIC, id);
    sector[16] = group as u8;
    for (block, encoded) in map.iter().zip(sector[17..].as_chunks_mut::<6>().0) {
        encoded[..2].copy_from_slice(&block.sector.to_le_bytes());
        encoded[2..].copy_from_slice(&block.hash.to_le_bytes());
    }
    seal(sector)
}

fn read_map<D: BlockDevice>(
    disk: &mut D,
    used: &Bitmap,
    entry: Entry,
    group: usize,
) -> Result<Map, Error> {
    let count = group_blocks(entry, group);
    let mut map = [Block::default(); BLOCKS_PER_MAP];
    if count == 0 {
        return Ok(map);
    }
    let sector = disk.read(u64::from(u32::from(entry.maps[group])))?;
    if record_generation(&sector, MAP_MAGIC) != Some(entry.id) || usize::from(sector[16]) != group {
        return Err(Error::Invalid);
    }
    for (index, (block, encoded)) in map
        .iter_mut()
        .zip(sector[17..].as_chunks::<6>().0)
        .enumerate()
    {
        block.sector = u16::from_le_bytes(encoded[..2].try_into().unwrap());
        block.hash = u32::from_le_bytes(encoded[2..].try_into().unwrap());
        if index < count {
            if !is_data(block.sector) || !used.marked(block.sector) {
                return Err(Error::Invalid);
            }
        } else if block.sector != 0 || block.hash != 0 {
            return Err(Error::Invalid);
        }
    }
    Ok(map)
}

fn read_block<D: BlockDevice>(disk: &mut D, block: Block) -> Result<Sector, Error> {
    let sector = disk.read(u64::from(u32::from(block.sector)))?;
    if checksum(&sector) != block.hash {
        return Err(Error::Invalid);
    }
    Ok(sector)
}
