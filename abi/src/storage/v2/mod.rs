//! Volume format version 2 (ADR 0126).
//!
//! The volume is an array of 4 KiB blocks with 64-bit addresses:
//!
//! - block 0, the volume header;
//! - blocks 1 and 2, the two superblock slots;
//! - two bitmap regions of `regions` blocks each, one per slot;
//! - the data blocks, which hold tree nodes and file data.
//!
//! Every record lives in one copy-on-write B+-tree keyed by an object
//! identity, an item kind and an offset: inodes with their owning domain
//! and charge, directory entries hashed by name, file chunks of up to
//! sixteen blocks held as extents with a checksum per block, quota records
//! per owner and orphans. A transaction writes new nodes, data and its
//! bitmap blocks to free space and the other slot's region, and commits by
//! writing that slot's superblock. Opening picks the valid superblock with
//! the highest generation, so an interrupted transaction leaves the
//! previous one.
//!
//! The volume holds no heap state: a fixed path of node buffers and at
//! most [`MAX_DIRTY`] bitmap blocks per transaction.

mod migrate;
mod node;

pub use migrate::{MigrateError, migrate};

use super::{
    SECTOR_BYTES,
    block::{BlockDevice, Error as BlockError},
};
use crate::ramfs::{MAX_NAME, valid_name};
use node::{Change, MAX_CHILDREN, MAX_VALUE};

pub const BLOCK_BYTES: usize = 4096;
pub type Block = [u8; BLOCK_BYTES];
const SECTORS_PER_BLOCK: u64 = (BLOCK_BYTES / SECTOR_BYTES) as u64;

const VOLUME_MAGIC: &[u8; 8] = b"NOVA-V02";
const SUPER_MAGIC: &[u8; 8] = b"NOVA-VS2";
const VERSION: u64 = 2;
const SUPER_SLOTS: [u64; 2] = [1, 2];
const REGION_START: u64 = 3;
/// Bitmap bytes per bitmap block, before its index and checksum.
const BITMAP_BYTES: usize = 4080;
const BITS_PER_BITMAP: u64 = (BITMAP_BYTES * 8) as u64;
/// The most bitmap blocks one transaction changes.
pub const MAX_DIRTY: usize = 32;
/// The deepest tree, enough for the ceiling of ADR 0098.
const MAX_HEIGHT: usize = 8;
/// Blocks of a file chunk.
pub const CHUNK_BLOCKS: usize = 16;
pub const CHUNK_BYTES: u64 = (CHUNK_BLOCKS * BLOCK_BYTES) as u64;
/// The most bytes one write transaction takes.
pub const MAX_WRITE: usize = CHUNK_BYTES as usize;
/// Blocks kept free for removals, which need new nodes before they free
/// anything.
pub const RESERVED_BLOCKS: u64 = 64;
/// The largest file, a quarter of the addressable bytes.
pub const MAX_FILE_BYTES: u64 = 1 << 62;
/// The smallest volume: the header, the slots, two regions and room for the
/// tree and the reserve.
pub const MIN_BLOCKS: u64 = 256;
/// The longest path below the volume's root, as for version 1: the VFS path
/// limit less the `/data` mount point.
pub const MAX_PATH_BYTES: usize = crate::vfs::MAX_PATH - "/data".len();

/// The system owner of records, such as the root directory.
pub const SYSTEM_OWNER: u64 = 0;
/// The volume's revision. Revision 1 counts each owner's records and keeps
/// the blocks that guarantees reserve (ADR 0129). A volume of revision 0,
/// written before, is read but not changed.
pub const REVISION: u8 = 1;
/// Blocks that each guarantee reserves beyond its unused data blocks, for
/// the tree's changes in its owner's transactions (ADR 0129).
pub const TREE_RESERVE: u64 = 32;

const INODE: u8 = 1;
const ENTRY: u8 = 2;
const CHUNK: u8 = 3;
const QUOTA: u8 = 4;
const ORPHAN: u8 = 5;
/// The object identity that holds orphan items.
const ORPHANS: u64 = u64::MAX;
const INODE_BYTES: usize = 56;
const QUOTA_BYTES: usize = 48;
/// A quota record of revision 0: guarantee, limit and blocks used.
const LEGACY_QUOTA_BYTES: usize = 32;
/// Where the superblock keeps the revision and the reserved blocks.
const REVISION_OFFSET: usize = 25;
const RESERVED_OFFSET: usize = 80 + 8 * MAX_DIRTY;
/// The root directory's identity.
pub const ROOT: u64 = 0;

/// A 512-byte-sector device as 4 KiB blocks of eight sectors each.
pub struct Sectors<D> {
    disk: D,
    blocks: u64,
}

impl<D> Sectors<D> {
    /// Use the first `sectors` sectors of `disk`, whole blocks only.
    pub fn new(disk: D, sectors: u64) -> Self {
        Self {
            disk,
            blocks: sectors / SECTORS_PER_BLOCK,
        }
    }

    pub fn into_inner(self) -> D {
        self.disk
    }
}

/// Whether the first sector of a volume starts a version-2 header. The
/// header's seal covers its whole block, which [`Volume::open`] checks.
pub fn is_header(sector: &[u8; SECTOR_BYTES]) -> bool {
    sector.starts_with(VOLUME_MAGIC) && le64(sector, 8) == VERSION
}

/// Fixed-size blocks with 64-bit addresses. A write returns once the block
/// is durable.
pub trait Store {
    fn blocks(&self) -> u64;
    fn read(&mut self, block: u64, output: &mut Block) -> Result<(), BlockError>;
    fn write(&mut self, block: u64, input: &Block) -> Result<(), BlockError>;
}

impl<D: BlockDevice> Store for Sectors<D> {
    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, block: u64, output: &mut Block) -> Result<(), BlockError> {
        for (index, sector) in output
            .as_chunks_mut::<SECTOR_BYTES>()
            .0
            .iter_mut()
            .enumerate()
        {
            *sector = self.disk.read(sector_address(block, index)?)?;
        }
        Ok(())
    }

    fn write(&mut self, block: u64, input: &Block) -> Result<(), BlockError> {
        for (index, sector) in input.as_chunks::<SECTOR_BYTES>().0.iter().enumerate() {
            self.disk.write(sector_address(block, index)?, sector)?;
        }
        Ok(())
    }
}

fn sector_address(block: u64, index: usize) -> Result<u64, BlockError> {
    block
        .checked_mul(SECTORS_PER_BLOCK)
        .and_then(|first| first.checked_add(index as u64))
        .ok_or(BlockError::Device)
}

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
    /// The transaction would change more bitmap blocks than it can hold.
    TooLarge,
    BufferTooSmall,
    /// The owner would pass a limit of its quota.
    OverQuota,
    /// A guarantee does not fit in the free blocks that others' guarantees
    /// and the reserve leave, or a limit is below what the owner holds.
    Overcommit,
    /// The volume has an older revision, which this version does not change.
    OldRevision,
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Directory,
}

/// An inode as the volume reports it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Node {
    pub id: u64,
    pub kind: Kind,
    pub len: u64,
    /// The owning domain's persistent identity.
    pub owner: u64,
    /// The data blocks charged to the owner for this file.
    pub charged: u64,
}

/// An owner's quota record (ADR 0129). The volume keeps the data blocks
/// and the records (inodes) charged to the owner. A limit of zero is none.
/// The guarantee reserves data blocks that no other owner may take.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Quota {
    pub guarantee: u64,
    pub limit: u64,
    pub used: u64,
    pub records: u64,
    pub record_limit: u64,
}

impl Quota {
    /// The free blocks this owner's guarantee keeps from other owners: its
    /// unused guaranteed blocks and the tree's reserve.
    pub fn reservation(&self) -> u64 {
        if self.guarantee == 0 {
            0
        } else {
            self.guarantee
                .saturating_sub(self.used)
                .saturating_add(TREE_RESERVE)
        }
    }
}

/// What [`Volume::check`] found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    pub files: u64,
    pub directories: u64,
    pub nodes: u64,
    pub data_blocks: u64,
    pub orphans: u64,
}

/// What a referenced block holds, as [`Volume::check`] reports it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use {
    Node,
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    id: u64,
    kind: u8,
    offset: u64,
}

impl Key {
    const MIN: Self = Self {
        id: 0,
        kind: 0,
        offset: 0,
    };

    const fn new(id: u64, kind: u8, offset: u64) -> Self {
        Self { id, kind, offset }
    }
}

/// CRC-32C (Castagnoli), reflected.
pub fn crc32c(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < 256 {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 != 0 {
                    (value >> 1) ^ 0x82f6_3b78
                } else {
                    value >> 1
                };
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    !bytes.iter().fold(!0_u32, |crc, &byte| {
        TABLE[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8)
    })
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// Where the regions and data lie on a volume of `blocks` blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Layout {
    blocks: u64,
    regions: u64,
    data_start: u64,
}

impl Layout {
    fn new(blocks: u64) -> Option<Self> {
        if blocks < MIN_BLOCKS {
            return None;
        }
        let regions = (blocks - REGION_START).div_ceil(BITS_PER_BITMAP + 2);
        let data_start = REGION_START + 2 * regions;
        (data_start < blocks).then_some(Self {
            blocks,
            regions,
            data_start,
        })
    }

    fn data_blocks(&self) -> u64 {
        self.blocks - self.data_start
    }

    fn region(&self, slot: usize) -> u64 {
        REGION_START + slot as u64 * self.regions
    }

    fn header(&self) -> Block {
        let mut block = [0; BLOCK_BYTES];
        block[..8].copy_from_slice(VOLUME_MAGIC);
        put64(&mut block, 8, VERSION);
        put64(&mut block, 16, self.blocks);
        put64(&mut block, 24, self.regions);
        put64(&mut block, 32, BLOCK_BYTES as u64);
        node::seal(&mut block);
        block
    }

    fn parse(block: &Block) -> Option<Self> {
        if !node::sealed(block)
            || &block[..8] != VOLUME_MAGIC
            || le64(block, 8) != VERSION
            || le64(block, 32) != BLOCK_BYTES as u64
        {
            return None;
        }
        Self::new(le64(block, 16)).filter(|layout| layout.regions == le64(block, 24))
    }
}

/// A committed transaction's superblock.
#[derive(Clone, Copy, Debug)]
struct Super {
    generation: u64,
    root: u64,
    height: usize,
    next_id: u64,
    used: u64,
    inodes: u64,
    hint: u64,
    dirty: [u64; MAX_DIRTY],
    dirty_len: usize,
    revision: u8,
    /// The sum of every owner's reservation.
    reserved: u64,
}

impl Super {
    fn encode(&self, layout: Layout) -> Block {
        let mut block = [0; BLOCK_BYTES];
        block[..8].copy_from_slice(SUPER_MAGIC);
        put64(&mut block, 8, self.generation);
        put64(&mut block, 16, self.root);
        block[24] = self.height as u8;
        block[REVISION_OFFSET] = self.revision;
        put64(&mut block, 32, self.next_id);
        put64(&mut block, 40, self.used);
        put64(&mut block, 48, self.inodes);
        put64(&mut block, 56, self.hint);
        put64(&mut block, 64, layout.blocks);
        block[72..74].copy_from_slice(&(self.dirty_len as u16).to_le_bytes());
        for (index, &dirty) in self.dirty[..self.dirty_len].iter().enumerate() {
            put64(&mut block, 80 + 8 * index, dirty);
        }
        put64(&mut block, RESERVED_OFFSET, self.reserved);
        node::seal(&mut block);
        block
    }

    fn decode(block: &Block, layout: Layout) -> Option<Self> {
        if !node::sealed(block) || &block[..8] != SUPER_MAGIC || le64(block, 64) != layout.blocks {
            return None;
        }
        let dirty_len = usize::from(u16::from_le_bytes([block[72], block[73]]));
        let height = usize::from(block[24]);
        let revision = block[REVISION_OFFSET];
        let reserved = le64(block, RESERVED_OFFSET);
        if dirty_len > MAX_DIRTY
            || height > MAX_HEIGHT
            || revision > REVISION
            || (revision == 0 && reserved != 0)
        {
            return None;
        }
        let mut dirty = [0; MAX_DIRTY];
        for (index, slot) in dirty[..dirty_len].iter_mut().enumerate() {
            *slot = le64(block, 80 + 8 * index);
            if *slot >= layout.regions {
                return None;
            }
        }
        let used = le64(block, 40);
        let generation = le64(block, 8);
        (generation != 0 && used <= layout.data_blocks()).then_some(Self {
            generation,
            root: le64(block, 16),
            height,
            next_id: le64(block, 32),
            used,
            inodes: le64(block, 48),
            hint: le64(block, 56),
            dirty,
            dirty_len,
            revision,
            reserved,
        })
    }
}

/// A bitmap block changed in the transaction: its committed bits and the
/// transaction's.
struct Dirty {
    index: u64,
    base: Block,
    new: Block,
}

/// An inode record's fields.
#[derive(Clone, Copy)]
struct Inode {
    kind: Kind,
    parent: u64,
    len: u64,
    owner: u64,
    charged: u64,
    /// The offset of its directory entry's key.
    entry: u64,
}

impl Inode {
    fn encode(&self) -> [u8; INODE_BYTES] {
        let mut bytes = [0; INODE_BYTES];
        bytes[0] = match self.kind {
            Kind::File => 1,
            Kind::Directory => 2,
        };
        put64(&mut bytes, 8, self.parent);
        put64(&mut bytes, 16, self.len);
        put64(&mut bytes, 24, self.owner);
        put64(&mut bytes, 32, self.charged);
        put64(&mut bytes, 40, self.entry);
        bytes
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != INODE_BYTES || bytes[1..8] != [0; 7] || bytes[48..] != [0; 8] {
            return Err(Error::Invalid);
        }
        let kind = match bytes[0] {
            1 => Kind::File,
            2 => Kind::Directory,
            _ => return Err(Error::Invalid),
        };
        let inode = Self {
            kind,
            parent: le64(bytes, 8),
            len: le64(bytes, 16),
            owner: le64(bytes, 24),
            charged: le64(bytes, 32),
            entry: le64(bytes, 40),
        };
        if inode.len > MAX_FILE_BYTES
            || (kind == Kind::Directory && (inode.len | inode.charged) != 0)
        {
            return Err(Error::Invalid);
        }
        Ok(inode)
    }
}

/// A file chunk: the block address and checksum of each of its blocks.
#[derive(Clone, Copy)]
struct Chunk {
    count: usize,
    blocks: [u64; CHUNK_BLOCKS],
    sums: [u32; CHUNK_BLOCKS],
}

impl Chunk {
    const EMPTY: Self = Self {
        count: 0,
        blocks: [0; CHUNK_BLOCKS],
        sums: [0; CHUNK_BLOCKS],
    };

    /// Encode as extents: runs of consecutive blocks, then the checksums.
    fn encode(&self, output: &mut [u8; MAX_VALUE]) -> usize {
        output[0] = self.count as u8;
        let mut runs = 0;
        let mut at = 2;
        let mut index = 0;
        while index < self.count {
            let start = self.blocks[index];
            let mut length = 1;
            while index + length < self.count
                && self.blocks[index + length] == start + length as u64
            {
                length += 1;
            }
            put64(output, at, start);
            output[at + 8] = length as u8;
            at += 9;
            runs += 1;
            index += length;
        }
        output[1] = runs;
        for sum in &self.sums[..self.count] {
            output[at..at + 4].copy_from_slice(&sum.to_le_bytes());
            at += 4;
        }
        at
    }

    fn decode(bytes: &[u8], layout: Layout) -> Result<Self, Error> {
        let count = usize::from(*bytes.first().ok_or(Error::Invalid)?);
        let runs = usize::from(*bytes.get(1).ok_or(Error::Invalid)?);
        if count == 0 || count > CHUNK_BLOCKS || bytes.len() != 2 + 9 * runs + 4 * count {
            return Err(Error::Invalid);
        }
        let mut chunk = Self::EMPTY;
        chunk.count = count;
        let mut filled = 0;
        for run in 0..runs {
            let at = 2 + 9 * run;
            let start = le64(bytes, at);
            let length = usize::from(bytes[at + 8]);
            if length == 0
                || filled + length > count
                || start < layout.data_start
                || start + length as u64 > layout.blocks
            {
                return Err(Error::Invalid);
            }
            for offset in 0..length {
                chunk.blocks[filled + offset] = start + offset as u64;
            }
            filled += length;
        }
        if filled != count {
            return Err(Error::Invalid);
        }
        let sums = 2 + 9 * runs;
        for (index, sum) in chunk.sums[..count].iter_mut().enumerate() {
            let at = sums + 4 * index;
            *sum = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        }
        Ok(chunk)
    }
}

/// The directory-entry bucket of a name: its 56-bit hash, with eight low
/// bits for up to 255 colliding names. An entry's offset is thus below
/// 2^64 − 1, so a cursor of the offset plus one never overflows.
fn bucket(name: &str) -> u64 {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    hash & !0xff
}

fn encode_entry(child: u64, kind: Kind, name: &str, output: &mut [u8; MAX_VALUE]) -> usize {
    put64(output, 0, child);
    output[8] = match kind {
        Kind::File => 1,
        Kind::Directory => 2,
    };
    output[9] = name.len() as u8;
    output[10..10 + name.len()].copy_from_slice(name.as_bytes());
    10 + name.len()
}

fn decode_entry(bytes: &[u8]) -> Result<(u64, Kind, &str), Error> {
    if bytes.len() < 10 || bytes.len() != 10 + usize::from(bytes[9]) {
        return Err(Error::Invalid);
    }
    let kind = match bytes[8] {
        1 => Kind::File,
        2 => Kind::Directory,
        _ => return Err(Error::Invalid),
    };
    let name = core::str::from_utf8(&bytes[10..]).map_err(|_| Error::Invalid)?;
    if !valid_name(name) {
        return Err(Error::Invalid);
    }
    Ok((le64(bytes, 0), kind, name))
}

/// How a change leaves a node, for its parent.
enum Up {
    Changed,
    Split(Key, u64),
    Emptied,
}

/// The working memory of an open volume, about 300 KiB: the caller keeps it
/// where it fits, such as kernel data, and lends it to one volume at a time.
pub struct Buffers {
    /// The nodes from the root to a leaf.
    path: [Block; MAX_HEIGHT],
    /// Nodes being split or built.
    scratch: [Block; 2],
    /// File data on its way to or from the store.
    data: Block,
    /// A bitmap block that allocation looks through.
    bits: Block,
    /// The bitmap blocks changed in the open transaction.
    dirty: [Dirty; MAX_DIRTY],
}

impl Buffers {
    pub const fn new() -> Self {
        const DIRTY: Dirty = Dirty {
            index: 0,
            base: [0; BLOCK_BYTES],
            new: [0; BLOCK_BYTES],
        };
        Self {
            path: [[0; BLOCK_BYTES]; MAX_HEIGHT],
            scratch: [[0; BLOCK_BYTES]; 2],
            data: [0; BLOCK_BYTES],
            bits: [0; BLOCK_BYTES],
            dirty: [DIRTY; MAX_DIRTY],
        }
    }
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

/// An opened single-writer volume of format version 2.
pub struct Volume<'b, S> {
    store: S,
    layout: Layout,
    /// The committed state and the slot that holds it.
    committed: Super,
    slot: usize,
    /// The working state of the open transaction, or the committed one.
    root: u64,
    height: usize,
    next_id: u64,
    used: u64,
    inodes: u64,
    hint: u64,
    generation: u64,
    in_transaction: bool,
    /// Free blocks the transaction may still allocate.
    free_now: u64,
    /// Whether the transaction may use the reserve.
    privileged: bool,
    /// The owner whose transaction allocates, with its reservation, which
    /// its own allocations may use.
    context: Option<(u64, u64)>,
    /// The sum of every owner's reservation in the working state.
    reserved: u64,
    dirty_len: usize,
    /// Whether orphans may wait to be reaped.
    orphans: bool,
    addresses: [u64; MAX_HEIGHT],
    slots: [usize; MAX_HEIGHT],
    buffers: &'b mut Buffers,
}

impl<'b, S: Store> Volume<'b, S> {
    /// Whether the store holds a version-2 volume header.
    pub fn probe(store: &mut S) -> Result<bool, Error> {
        let mut block = [0; BLOCK_BYTES];
        store.read(0, &mut block)?;
        Ok(Layout::parse(&block).is_some_and(|layout| layout.blocks == store.blocks()))
    }

    /// Format the whole store as an empty volume. The header goes last, so
    /// an interrupted format leaves no volume.
    pub fn format(mut store: S, buffers: &'b mut Buffers) -> Result<Self, Error> {
        let layout = Layout::new(store.blocks()).ok_or(Error::TooLong)?;
        let zero = [0; BLOCK_BYTES];
        store.write(0, &zero)?;
        for block in SUPER_SLOTS {
            store.write(block, &zero)?;
        }
        for block in REGION_START..layout.data_start {
            store.write(block, &zero)?;
        }
        let empty = Super {
            generation: 0,
            root: 0,
            height: 0,
            next_id: ROOT + 1,
            used: 0,
            inodes: 0,
            hint: 0,
            dirty: [0; MAX_DIRTY],
            dirty_len: 0,
            revision: REVISION,
            reserved: 0,
        };
        let mut volume = Self::with(store, buffers, layout, empty, 1);
        volume.transaction(|volume| {
            let root = Inode {
                kind: Kind::Directory,
                parent: ROOT,
                len: 0,
                owner: SYSTEM_OWNER,
                charged: 0,
                entry: 0,
            };
            volume.put(Key::new(ROOT, INODE, 0), &root.encode())?;
            volume.inodes = 1;
            volume.charge_record(SYSTEM_OWNER, 1)
        })?;
        volume.store.write(0, &layout.header())?;
        Ok(volume)
    }

    /// Open the volume at the valid superblock with the highest generation.
    pub fn open(mut store: S, mut buffers: &'b mut Buffers) -> Result<Self, Error> {
        let mut block = [0; BLOCK_BYTES];
        store.read(0, &mut block)?;
        let layout = Layout::parse(&block)
            .filter(|layout| layout.blocks == store.blocks())
            .ok_or(Error::Unformatted)?;
        let mut supers = [None; 2];
        for (slot, &address) in SUPER_SLOTS.iter().enumerate() {
            store.read(address, &mut block)?;
            supers[slot] = Super::decode(&block, layout);
        }
        let mut order = [0, 1];
        if supers[1].map(|sb| sb.generation) > supers[0].map(|sb| sb.generation) {
            order = [1, 0];
        }
        for slot in order {
            let Some(committed) = supers[slot] else {
                continue;
            };
            // A sealed but impossible budget is an accounting error. Do not
            // silently roll back to a previous generation and discard files.
            if committed.reserved > layout.data_blocks() - committed.used {
                return Err(Error::Invalid);
            }
            let mut volume = Self::with(store, buffers, layout, committed, slot);
            if volume.height == 0 {
                return Err(Error::Invalid);
            }
            match volume.read_node(committed.root, committed.height - 1, 0) {
                Ok(()) => return Ok(volume),
                Err(Error::Invalid) => (store, buffers) = (volume.store, volume.buffers),
                Err(other) => return Err(other),
            }
        }
        Err(Error::Invalid)
    }

    fn with(
        store: S,
        buffers: &'b mut Buffers,
        layout: Layout,
        committed: Super,
        slot: usize,
    ) -> Self {
        Self {
            store,
            layout,
            committed,
            slot,
            root: committed.root,
            height: committed.height,
            next_id: committed.next_id,
            used: committed.used,
            inodes: committed.inodes,
            hint: committed.hint,
            generation: committed.generation,
            in_transaction: false,
            free_now: 0,
            privileged: false,
            context: None,
            reserved: committed.reserved,
            dirty_len: 0,
            orphans: true,
            addresses: [0; MAX_HEIGHT],
            slots: [0; MAX_HEIGHT],
            buffers,
        }
    }

    pub fn into_store(self) -> S {
        self.store
    }

    pub fn store_ref(&self) -> &S {
        &self.store
    }

    /// The store, for tests that inject failures into an open volume.
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    pub fn generation(&self) -> u64 {
        self.committed.generation
    }

    /// Data blocks not used by the committed state.
    pub fn free_blocks(&self) -> u64 {
        self.layout.data_blocks() - self.committed.used
    }

    pub fn data_blocks(&self) -> u64 {
        self.layout.data_blocks()
    }

    pub fn inodes(&self) -> u64 {
        self.committed.inodes
    }

    pub fn revision(&self) -> u8 {
        self.committed.revision
    }

    /// The blocks that guarantees keep free, beside the reserve.
    pub fn reserved_blocks(&self) -> u64 {
        self.committed.reserved
    }

    /// Start allocating at `block`, or the first data block after it. For
    /// placement tests and tools; the next transaction keeps it.
    pub fn set_allocation_hint(&mut self, block: u64) {
        let index = block.saturating_sub(self.layout.data_start) / BITS_PER_BITMAP;
        self.hint = index.min(self.layout.regions - 1);
        self.committed.hint = self.hint;
    }

    // ---- Transactions ----

    /// Run `body` as one transaction: commit it if it succeeds, and drop
    /// everything it did otherwise.
    fn transaction<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        assert!(!self.in_transaction);
        if self.committed.generation == u64::MAX {
            return Err(Error::Invalid);
        }
        // The other slot's state stops being a fallback first: its blocks
        // may be reused from now on.
        let zero = [0; BLOCK_BYTES];
        self.store.write(SUPER_SLOTS[1 - self.slot], &zero)?;
        self.in_transaction = true;
        self.generation = self.committed.generation + 1;
        self.free_now = self.layout.data_blocks() - self.committed.used;
        self.privileged = false;
        self.context = None;
        let result = body(self).and_then(|value| self.commit().map(|()| value));
        if result.is_err() {
            self.abort();
        }
        self.context = None;
        self.in_transaction = false;
        result
    }

    fn commit(&mut self) -> Result<(), Error> {
        let slot = 1 - self.slot;
        let region = self.layout.region(slot);
        for index in 0..self.dirty_len {
            let dirty = &mut self.buffers.dirty[index];
            put64(&mut dirty.new, BITMAP_BYTES, dirty.index);
            node::seal(&mut dirty.new);
            self.store.write(region + dirty.index, &dirty.new)?;
        }
        // The other slot's region still holds the state before the
        // committed one: bring over what the committed transaction changed.
        for &index in &self.committed.dirty[..self.committed.dirty_len] {
            if self.buffers.dirty[..self.dirty_len]
                .iter()
                .any(|dirty| dirty.index == index)
            {
                continue;
            }
            self.store.read(
                self.layout.region(self.slot) + index,
                &mut self.buffers.data,
            )?;
            self.store.write(region + index, &self.buffers.data)?;
        }
        let mut committed = Super {
            generation: self.generation,
            root: self.root,
            height: self.height,
            next_id: self.next_id,
            used: self.used,
            inodes: self.inodes,
            hint: self.hint,
            dirty: [0; MAX_DIRTY],
            dirty_len: self.dirty_len,
            revision: self.committed.revision,
            reserved: self.reserved,
        };
        for (slot, dirty) in committed
            .dirty
            .iter_mut()
            .zip(&self.buffers.dirty[..self.dirty_len])
        {
            *slot = dirty.index;
        }
        self.store
            .write(SUPER_SLOTS[slot], &committed.encode(self.layout))?;
        self.committed = committed;
        self.slot = slot;
        self.dirty_len = 0;
        Ok(())
    }

    fn abort(&mut self) {
        let committed = self.committed;
        self.root = committed.root;
        self.height = committed.height;
        self.next_id = committed.next_id;
        self.used = committed.used;
        self.inodes = committed.inodes;
        self.hint = committed.hint;
        self.generation = committed.generation;
        self.reserved = committed.reserved;
        self.dirty_len = 0;
    }

    // ---- Allocation ----

    /// The dirty entry of bitmap block `index`, loading it if needed.
    fn load_bitmap(&mut self, index: u64) -> Result<usize, Error> {
        if let Some(position) = self.buffers.dirty[..self.dirty_len]
            .iter()
            .position(|dirty| dirty.index == index)
        {
            return Ok(position);
        }
        if self.dirty_len == MAX_DIRTY {
            return Err(Error::TooLarge);
        }
        let position = self.dirty_len;
        let address = self.layout.region(self.slot) + index;
        let dirty = &mut self.buffers.dirty[position];
        self.store.read(address, &mut dirty.base)?;
        if dirty.base != [0; BLOCK_BYTES]
            && (!node::sealed(&dirty.base) || le64(&dirty.base, BITMAP_BYTES) != index)
        {
            return Err(Error::Invalid);
        }
        dirty.index = index;
        dirty.new = dirty.base;
        self.dirty_len += 1;
        Ok(position)
    }

    fn bit_of(&self, block: u64) -> Result<(u64, usize), Error> {
        if block < self.layout.data_start || block >= self.layout.blocks {
            return Err(Error::Invalid);
        }
        let bit = block - self.layout.data_start;
        Ok((bit / BITS_PER_BITMAP, (bit % BITS_PER_BITMAP) as usize))
    }

    /// Allocate a data block that the committed state does not use.
    fn allocate(&mut self) -> Result<u64, Error> {
        // Other owners' reservations stay free; the transaction's owner
        // may use its own.
        let own = self.context.map_or(0, |(_, reservation)| reservation);
        let floor = if self.privileged {
            0
        } else {
            self.reserved
                .checked_sub(own)
                .and_then(|others| others.checked_add(RESERVED_BLOCKS))
                .ok_or(Error::Invalid)?
        };
        if self.free_now <= floor {
            return Err(Error::Full);
        }
        let regions = self.layout.regions;
        for step in 0..regions {
            let index = (self.hint + step) % regions;
            // A clean bitmap block is read only to look for a free bit.
            let free = match self.buffers.dirty[..self.dirty_len]
                .iter()
                .position(|dirty| dirty.index == index)
            {
                Some(position) => self.free_bit(position),
                None => {
                    self.store.read(
                        self.layout.region(self.slot) + index,
                        &mut self.buffers.bits,
                    )?;
                    if first_clear(&self.buffers.bits, &self.buffers.bits, self.bits_in(index))
                        .is_none()
                    {
                        continue;
                    }
                    let position = self.load_bitmap(index)?;
                    self.free_bit(position)
                }
            };
            let Some((position, bit)) = free else {
                continue;
            };
            self.buffers.dirty[position].new[bit / 8] |= 1 << (bit % 8);
            self.free_now -= 1;
            self.used += 1;
            self.hint = index;
            return Ok(self.layout.data_start + index * BITS_PER_BITMAP + bit as u64);
        }
        Err(Error::Full)
    }

    fn bits_in(&self, index: u64) -> usize {
        (self.layout.data_blocks() - index * BITS_PER_BITMAP).min(BITS_PER_BITMAP) as usize
    }

    fn free_bit(&self, position: usize) -> Option<(usize, usize)> {
        let dirty = &self.buffers.dirty[position];
        first_clear(&dirty.base, &dirty.new, self.bits_in(dirty.index)).map(|bit| (position, bit))
    }

    /// Release `block`. One the transaction allocated is free again at
    /// once; one the committed state uses becomes free at the commit.
    fn release(&mut self, block: u64) -> Result<(), Error> {
        let (index, bit) = self.bit_of(block)?;
        let position = self.load_bitmap(index)?;
        let dirty = &mut self.buffers.dirty[position];
        let mask = 1 << (bit % 8);
        if dirty.new[bit / 8] & mask == 0 {
            return Err(Error::Invalid);
        }
        dirty.new[bit / 8] &= !mask;
        if dirty.base[bit / 8] & mask == 0 {
            self.free_now += 1;
        }
        self.used -= 1;
        Ok(())
    }

    /// Whether the transaction allocated `block`, which no committed state
    /// references.
    fn fresh(&self, block: u64) -> bool {
        let Ok((index, bit)) = self.bit_of(block) else {
            return false;
        };
        let mask = 1 << (bit % 8);
        self.buffers.dirty[..self.dirty_len].iter().any(|dirty| {
            dirty.index == index
                && dirty.base[bit / 8] & mask == 0
                && dirty.new[bit / 8] & mask != 0
        })
    }

    // ---- The tree ----

    fn read_node(&mut self, address: u64, level: usize, into: usize) -> Result<(), Error> {
        if address < self.layout.data_start || address >= self.layout.blocks {
            return Err(Error::Invalid);
        }
        let buffer = &mut self.buffers.path[into];
        self.store.read(address, buffer)?;
        node::verify(buffer, level as u8)
    }

    /// Fill the path from the root to the leaf that holds or would hold
    /// `key`.
    fn descend(&mut self, key: Key) -> Result<(), Error> {
        if self.height == 0 {
            node::empty(&mut self.buffers.path[0], 0);
            self.addresses[0] = 0;
            return Ok(());
        }
        let mut address = self.root;
        for level in (0..self.height).rev() {
            self.read_node(address, level, level)?;
            self.addresses[level] = address;
            if level > 0 {
                let index = node::child_index(&self.buffers.path[level], key);
                self.slots[level] = index;
                address = node::child(&self.buffers.path[level], index);
            }
        }
        Ok(())
    }

    /// The first item with a key of at least `key`, its value copied to
    /// `output`.
    fn seek(
        &mut self,
        key: Key,
        output: &mut [u8; MAX_VALUE],
    ) -> Result<Option<(Key, usize)>, Error> {
        self.descend(key)?;
        if self.height == 0 {
            return Ok(None);
        }
        let mut index = match node::leaf_find(&self.buffers.path[0], key) {
            Ok(index) | Err(index) => index,
        };
        if index == node::count(&self.buffers.path[0]) {
            // Step to the next leaf through the lowest ancestor with a
            // further child.
            let Some(level) = (1..self.height)
                .find(|&level| self.slots[level] + 1 < node::count(&self.buffers.path[level]))
            else {
                return Ok(None);
            };
            self.slots[level] += 1;
            let mut address = node::child(&self.buffers.path[level], self.slots[level]);
            for below in (0..level).rev() {
                self.read_node(address, below, below)?;
                self.addresses[below] = address;
                if below > 0 {
                    self.slots[below] = 0;
                    address = node::child(&self.buffers.path[below], 0);
                }
            }
            index = 0;
        }
        let found = node::leaf_key(&self.buffers.path[0], index);
        let value = node::leaf_value(&self.buffers.path[0], index);
        output[..value.len()].copy_from_slice(value);
        Ok(Some((found, value.len())))
    }

    fn get(&mut self, key: Key, output: &mut [u8; MAX_VALUE]) -> Result<Option<usize>, Error> {
        Ok(self
            .seek(key, output)?
            .and_then(|(found, length)| (found == key).then_some(length)))
    }

    fn put(&mut self, key: Key, value: &[u8]) -> Result<(), Error> {
        self.change(Change::Put(key, value))
    }

    fn delete(&mut self, key: Key) -> Result<(), Error> {
        self.change(Change::Delete(key))
    }

    fn change(&mut self, change: Change<'_>) -> Result<(), Error> {
        assert!(self.in_transaction);
        let key = match change {
            Change::Put(key, _) | Change::Delete(key) => key,
        };
        self.descend(key)?;
        if self.height == 0 {
            self.height = 1;
        }
        let found = node::leaf_find(&self.buffers.path[0], key).is_ok();
        if matches!(change, Change::Delete(_)) && !found {
            return Err(Error::NotFound);
        }
        let [left, right] = &mut self.buffers.scratch;
        let (items, split) = node::rebuild_leaf(&self.buffers.path[0], change, left, right);
        self.buffers.path[0] = self.buffers.scratch[0];
        let up = match split {
            Some(separator) => {
                let address = self.write_new(1)?;
                Up::Split(separator, address)
            }
            None if items == 0 => Up::Emptied,
            None => Up::Changed,
        };
        self.propagate(up)?;
        self.collapse()
    }

    /// Write `path[level]` copy-on-write: in place if the transaction
    /// allocated its block, to a new block otherwise. Return its address.
    fn write_path(&mut self, level: usize) -> Result<u64, Error> {
        let old = self.addresses[level];
        node::set_generation(&mut self.buffers.path[level], self.generation);
        node::seal(&mut self.buffers.path[level]);
        let address = if old != 0 && self.fresh(old) {
            old
        } else {
            let address = self.allocate()?;
            if old != 0 {
                self.release(old)?;
            }
            address
        };
        self.store.write(address, &self.buffers.path[level])?;
        self.addresses[level] = address;
        Ok(address)
    }

    /// Write `scratch[which]` to a new block.
    fn write_new(&mut self, which: usize) -> Result<u64, Error> {
        let address = self.allocate()?;
        node::set_generation(&mut self.buffers.scratch[which], self.generation);
        node::seal(&mut self.buffers.scratch[which]);
        self.store.write(address, &self.buffers.scratch[which])?;
        Ok(address)
    }

    fn propagate(&mut self, mut up: Up) -> Result<(), Error> {
        let top = self.height - 1;
        let mut level = 0;
        loop {
            match up {
                Up::Emptied => {
                    let old = self.addresses[level];
                    if old != 0 {
                        self.release(old)?;
                    }
                    if level == top {
                        self.root = 0;
                        self.height = 0;
                        return Ok(());
                    }
                    let parent = &mut self.buffers.path[level + 1];
                    node::remove_child(parent, self.slots[level + 1]);
                    up = if node::count(parent) == 0 {
                        Up::Emptied
                    } else {
                        Up::Changed
                    };
                }
                Up::Changed => {
                    let old = self.addresses[level];
                    let address = self.write_path(level)?;
                    if level == top {
                        self.root = address;
                        return Ok(());
                    }
                    if address == old {
                        return Ok(());
                    }
                    node::set_child(
                        &mut self.buffers.path[level + 1],
                        self.slots[level + 1],
                        address,
                    );
                    up = Up::Changed;
                }
                Up::Split(separator, right) => {
                    let left = self.write_path(level)?;
                    if level == top {
                        if self.height == MAX_HEIGHT {
                            return Err(Error::TooLarge);
                        }
                        let first = node::first_key(&self.buffers.path[level]);
                        node::write_internal(
                            &mut self.buffers.scratch[0],
                            level as u8 + 1,
                            &[(first, left), (separator, right)],
                        );
                        self.root = self.write_new(0)?;
                        self.height += 1;
                        return Ok(());
                    }
                    let index = self.slots[level + 1];
                    let parent = &mut self.buffers.path[level + 1];
                    node::set_child(parent, index, left);
                    if node::count(parent) < MAX_CHILDREN {
                        node::insert_child(parent, index + 1, separator, right);
                        up = Up::Changed;
                    } else {
                        let first = node::split_internal(
                            parent,
                            &mut self.buffers.scratch[1],
                            index + 1,
                            separator,
                            right,
                        );
                        let address = self.write_new(1)?;
                        up = Up::Split(first, address);
                    }
                }
            }
            level += 1;
        }
    }

    /// Drop roots with one child.
    fn collapse(&mut self) -> Result<(), Error> {
        while self.height > 1 {
            self.read_node(self.root, self.height - 1, 0)?;
            if node::count(&self.buffers.path[0]) != 1 {
                break;
            }
            let child = node::child(&self.buffers.path[0], 0);
            let old = self.root;
            self.release(old)?;
            self.root = child;
            self.height -= 1;
        }
        Ok(())
    }

    // ---- Records ----

    fn inode(&mut self, id: u64) -> Result<Inode, Error> {
        let mut value = [0; MAX_VALUE];
        let length = self
            .get(Key::new(id, INODE, 0), &mut value)?
            .ok_or(Error::NotFound)?;
        Inode::decode(&value[..length])
    }

    fn set_inode(&mut self, id: u64, inode: &Inode) -> Result<(), Error> {
        self.put(Key::new(id, INODE, 0), &inode.encode())
    }

    /// The entry of `name` in directory `parent`: its key offset and child.
    fn find(&mut self, parent: u64, name: &str) -> Result<Option<(u64, u64, Kind)>, Error> {
        let first = bucket(name);
        let mut value = [0; MAX_VALUE];
        let mut key = Key::new(parent, ENTRY, first);
        while let Some((found, length)) = self.seek(key, &mut value)? {
            if found.id != parent || found.kind != ENTRY || found.offset > first | 0xff {
                break;
            }
            let (child, kind, entry) = decode_entry(&value[..length])?;
            if entry == name {
                return Ok(Some((found.offset, child, kind)));
            }
            key = Key::new(parent, ENTRY, found.offset + 1);
        }
        Ok(None)
    }

    /// A free key offset for `name` in directory `parent`.
    fn free_entry(&mut self, parent: u64, name: &str) -> Result<u64, Error> {
        let first = bucket(name);
        let mut value = [0; MAX_VALUE];
        let mut candidate = first;
        let mut key = Key::new(parent, ENTRY, first);
        while let Some((found, _)) = self.seek(key, &mut value)? {
            if found.id != parent || found.kind != ENTRY || found.offset != candidate {
                break;
            }
            if candidate == first | 0xfe {
                return Err(Error::Full);
            }
            candidate += 1;
            key = Key::new(parent, ENTRY, candidate);
        }
        Ok(candidate)
    }

    /// The bytes of the path of `id` below the root, separators included.
    fn path_len(&mut self, mut id: u64) -> Result<usize, Error> {
        let mut length = 0;
        let mut value = [0; MAX_VALUE];
        for _ in 0..=MAX_PATH_BYTES {
            if id == ROOT {
                return Ok(length);
            }
            let inode = self.inode(id)?;
            let entry = self
                .get(Key::new(inode.parent, ENTRY, inode.entry), &mut value)?
                .ok_or(Error::Invalid)?;
            length += 1 + decode_entry(&value[..entry])?.2.len();
            id = inode.parent;
        }
        Err(Error::Invalid)
    }

    /// The longest path below directory `id`, relative to it.
    fn deepest_below(&mut self, id: u64) -> Result<usize, Error> {
        // Each level: a directory, the cursor of its last entry and the
        // length of its path relative to `id`.
        let mut stack = [(0_u64, None::<u64>, 0_usize); MAX_PATH_BYTES / 2 + 1];
        stack[0] = (id, None, 0);
        let mut depth = 1;
        let mut deepest = 0;
        let mut name = [0; MAX_NAME];
        while depth > 0 {
            let (directory, cursor, length) = stack[depth - 1];
            let Some((next, child, bytes)) = self.next(directory, cursor, &mut name)? else {
                depth -= 1;
                continue;
            };
            stack[depth - 1].1 = Some(next);
            let below = length + 1 + bytes;
            deepest = deepest.max(below);
            if self.inode(child)?.kind == Kind::Directory {
                if depth == stack.len() {
                    return Err(Error::Invalid);
                }
                stack[depth] = (child, None, below);
                depth += 1;
            }
        }
        Ok(deepest)
    }

    fn has_children(&mut self, id: u64) -> Result<bool, Error> {
        let mut value = [0; MAX_VALUE];
        Ok(self
            .seek(Key::new(id, ENTRY, 0), &mut value)?
            .is_some_and(|(found, _)| found.id == id && found.kind == ENTRY))
    }

    fn directory(&mut self, id: u64) -> Result<(), Error> {
        match self.inode(id)?.kind {
            Kind::Directory => Ok(()),
            Kind::File => Err(Error::NotDirectory),
        }
    }

    /// Change `owner`'s quota record with `change`, keeping the sum of
    /// reservations and the transaction owner's own.
    fn update_quota(
        &mut self,
        owner: u64,
        change: impl FnOnce(&mut Quota) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let old = self.quota(owner)?;
        let mut quota = old;
        change(&mut quota)?;
        self.reserved = self
            .reserved
            .checked_sub(old.reservation())
            .and_then(|others| others.checked_add(quota.reservation()))
            .ok_or(Error::Invalid)?;
        if let Some((context, reservation)) = &mut self.context
            && *context == owner
        {
            *reservation = quota.reservation();
        }
        self.set_quota_record(owner, quota)
    }

    /// Add `delta` data blocks to the usage of `owner`, within its limit.
    fn charge(&mut self, owner: u64, delta: i64) -> Result<(), Error> {
        if delta == 0 {
            return Ok(());
        }
        self.update_quota(owner, |quota| {
            quota.used = quota.used.checked_add_signed(delta).ok_or(Error::Invalid)?;
            if delta > 0 && quota.limit != 0 && quota.used > quota.limit {
                return Err(Error::OverQuota);
            }
            Ok(())
        })
    }

    /// Add `delta` records to the count of `owner`, within its limit.
    fn charge_record(&mut self, owner: u64, delta: i64) -> Result<(), Error> {
        self.update_quota(owner, |quota| {
            quota.records = quota
                .records
                .checked_add_signed(delta)
                .ok_or(Error::Invalid)?;
            if delta > 0 && quota.record_limit != 0 && quota.records > quota.record_limit {
                return Err(Error::OverQuota);
            }
            Ok(())
        })
    }

    /// Let the transaction allocate for `owner`, using its reservation.
    fn allocate_for(&mut self, owner: u64) -> Result<(), Error> {
        let reservation = self.quota(owner)?.reservation();
        self.context = Some((owner, reservation));
        Ok(())
    }

    fn set_quota_record(&mut self, owner: u64, quota: Quota) -> Result<(), Error> {
        let key = Key::new(owner, QUOTA, 0);
        if quota == Quota::default() {
            return match self.delete(key) {
                Err(Error::NotFound) => Ok(()),
                other => other,
            };
        }
        let mut bytes = [0; QUOTA_BYTES];
        put64(&mut bytes, 0, quota.guarantee);
        put64(&mut bytes, 8, quota.limit);
        put64(&mut bytes, 16, quota.used);
        put64(&mut bytes, 24, quota.records);
        put64(&mut bytes, 32, quota.record_limit);
        self.put(key, &bytes)
    }

    /// The quota record of `owner`.
    pub fn quota(&mut self, owner: u64) -> Result<Quota, Error> {
        let mut value = [0; MAX_VALUE];
        let legacy = self.committed.revision == 0;
        let quota = match self.get(Key::new(owner, QUOTA, 0), &mut value)? {
            None => Ok(Quota::default()),
            Some(QUOTA_BYTES) if !legacy && value[40..48] == [0; 8] => Ok(Quota {
                guarantee: le64(&value, 0),
                limit: le64(&value, 8),
                used: le64(&value, 16),
                records: le64(&value, 24),
                record_limit: le64(&value, 32),
            }),
            Some(LEGACY_QUOTA_BYTES) if legacy && value[24..32] == [0; 8] => Ok(Quota {
                guarantee: le64(&value, 0),
                limit: le64(&value, 8),
                used: le64(&value, 16),
                records: 0,
                record_limit: 0,
            }),
            Some(_) => Err(Error::Invalid),
        }?;
        if quota.guarantee > self.layout.data_blocks()
            || quota.used > self.layout.data_blocks()
            || (quota.limit != 0 && quota.guarantee.max(quota.used) > quota.limit)
            || (quota.record_limit != 0 && quota.records > quota.record_limit)
            || (!legacy && quota.reservation() > self.reserved)
        {
            return Err(Error::Invalid);
        }
        Ok(quota)
    }

    /// Set `owner`'s data block guarantee and limit; a limit of zero is
    /// none. The limit must cover the guarantee and the blocks the owner
    /// uses. A larger reservation must fit in the free blocks that the
    /// reserve and the other owners' reservations leave (ADR 0129).
    pub fn set_quota(&mut self, owner: u64, guarantee: u64, limit: u64) -> Result<(), Error> {
        let old = self.quota_for_update(owner)?;
        self.transaction(|volume| {
            volume.replace_limits(owner, old, guarantee, limit, old.record_limit)
        })
    }

    fn replace_limits(
        &mut self,
        owner: u64,
        old: Quota,
        guarantee: u64,
        limit: u64,
        record_limit: u64,
    ) -> Result<(), Error> {
        if limit != 0 && guarantee > limit {
            return Err(Error::Invalid);
        }
        if guarantee > self.layout.data_blocks() {
            return Err(Error::Overcommit);
        }
        if record_limit != 0 && old.records > record_limit {
            return Err(Error::Overcommit);
        }
        if limit != 0 && old.used > limit {
            return Err(Error::Overcommit);
        }
        let new = Quota {
            guarantee,
            limit,
            record_limit,
            ..old
        };
        let others = self
            .reserved
            .checked_sub(old.reservation())
            .ok_or(Error::Invalid)?;
        let reserved = others
            .checked_add(new.reservation())
            .ok_or(Error::Overcommit)?;
        let growing = new.reservation() > old.reservation();
        let floor = reserved
            .checked_add(RESERVED_BLOCKS)
            .ok_or(Error::Overcommit)?;
        if growing && floor > self.free_blocks() {
            return Err(Error::Overcommit);
        }

        // Copy the quota path using the old floor. A split may consume
        // additional blocks, so check the final cost before committing.
        self.context = Some((owner, old.reservation()));
        self.set_quota_record(owner, new)?;
        if growing && floor > self.layout.data_blocks() - self.used {
            return Err(Error::Overcommit);
        }
        self.reserved = reserved;
        Ok(())
    }

    /// Set the most records `owner` may hold; zero is none. It must cover
    /// the records the owner holds.
    pub fn set_record_limit(&mut self, owner: u64, limit: u64) -> Result<(), Error> {
        let mut quota = self.quota_for_update(owner)?;
        if limit != 0 && quota.records > limit {
            return Err(Error::Overcommit);
        }
        quota.record_limit = limit;
        self.transaction(|volume| volume.set_quota_record(owner, quota))
    }

    // Validate the source before a transaction invalidates its fallback
    // superblock. Reaping pending orphans can change this owner's usage.
    fn quota_for_update(&mut self, owner: u64) -> Result<Quota, Error> {
        if self.committed.revision < REVISION {
            return Err(Error::OldRevision);
        }
        let quota = self.quota(owner)?;
        if self.orphans {
            self.reap()?;
            return self.quota(owner);
        }
        Ok(quota)
    }

    // ---- The namespace ----

    /// Run a mutation after reaping orphans left by an interrupted removal.
    fn mutate<T>(&mut self, body: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.committed.revision < REVISION {
            return Err(Error::OldRevision);
        }
        self.reap()?;
        self.transaction(body)
    }

    pub fn node(&mut self, id: u64) -> Result<Node, Error> {
        let inode = self.inode(id)?;
        Ok(Node {
            id,
            kind: inode.kind,
            len: inode.len,
            owner: inode.owner,
            charged: inode.charged,
        })
    }

    pub fn lookup<'a>(&mut self, parts: impl IntoIterator<Item = &'a str>) -> Result<Node, Error> {
        self.lookup_from(ROOT, parts)
    }

    /// Resolve `parts` below directory `base`.
    pub fn lookup_from<'a>(
        &mut self,
        base: u64,
        parts: impl IntoIterator<Item = &'a str>,
    ) -> Result<Node, Error> {
        let mut id = base;
        for name in parts {
            self.directory(id)?;
            id = self.find(id, name)?.ok_or(Error::NotFound)?.1;
        }
        self.node(id)
    }

    /// The entry of directory `parent` after cursor `after`, or the first
    /// with `None`: its cursor and child, with its name copied to `output`.
    pub fn next(
        &mut self,
        parent: u64,
        after: Option<u64>,
        output: &mut [u8],
    ) -> Result<Option<(u64, u64, usize)>, Error> {
        self.directory(parent)?;
        let start = match after {
            None => 0,
            Some(u64::MAX) => return Ok(None),
            Some(cursor) => cursor + 1,
        };
        let mut value = [0; MAX_VALUE];
        let Some((found, length)) = self.seek(Key::new(parent, ENTRY, start), &mut value)? else {
            return Ok(None);
        };
        if found.id != parent || found.kind != ENTRY {
            return Ok(None);
        }
        let (child, _, name) = decode_entry(&value[..length])?;
        output
            .get_mut(..name.len())
            .ok_or(Error::BufferTooSmall)?
            .copy_from_slice(name.as_bytes());
        Ok(Some((found.offset, child, name.len())))
    }

    pub fn create(
        &mut self,
        parent: u64,
        name: &str,
        kind: Kind,
        owner: u64,
    ) -> Result<u64, Error> {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        self.mutate(|volume| {
            volume.directory(parent)?;
            if volume.find(parent, name)?.is_some() {
                return Err(Error::Exists);
            }
            if volume.path_len(parent)? + 1 + name.len() > MAX_PATH_BYTES {
                return Err(Error::InvalidName);
            }
            volume.allocate_for(owner)?;
            volume.charge_record(owner, 1)?;
            let id = volume.next_id;
            volume.next_id = id
                .checked_add(1)
                .filter(|&next| next != ORPHANS)
                .ok_or(Error::Full)?;
            let entry = volume.free_entry(parent, name)?;
            let mut value = [0; MAX_VALUE];
            let length = encode_entry(id, kind, name, &mut value);
            volume.put(Key::new(parent, ENTRY, entry), &value[..length])?;
            let inode = Inode {
                kind,
                parent,
                len: 0,
                owner,
                charged: 0,
                entry,
            };
            volume.set_inode(id, &inode)?;
            volume.inodes += 1;
            Ok(id)
        })
    }

    /// Move `id` to `name` in directory `parent` in one transaction.
    pub fn rename(&mut self, id: u64, parent: u64, name: &str) -> Result<(), Error> {
        self.mutate(|volume| volume.rename_in_transaction(id, parent, name))
    }

    /// Publish a group of namespace changes and optional owner limits in one
    /// superblock. All names and limits are checked before the commit.
    pub fn publish(
        &mut self,
        moves: &[(u64, u64, &str)],
        limits: Option<(u64, u64, u64, u64)>,
    ) -> Result<(), Error> {
        self.mutate(|volume| {
            for &(id, parent, name) in moves {
                volume.rename_in_transaction(id, parent, name)?;
            }
            if let Some((owner, guarantee, limit, records)) = limits {
                let old = volume.quota(owner)?;
                volume.replace_limits(owner, old, guarantee, limit, records)?;
            }
            Ok(())
        })
    }

    fn rename_in_transaction(&mut self, id: u64, parent: u64, name: &str) -> Result<(), Error> {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        if id == ROOT {
            return Err(Error::InvalidName);
        }

        let mut inode = self.inode(id)?;
        if inode.parent == ORPHANS {
            return Err(Error::NotFound);
        }
        self.directory(parent)?;
        if let Some((_, existing, _)) = self.find(parent, name)? {
            return if existing == id {
                Ok(())
            } else {
                Err(Error::Exists)
            };
        }
        // No directory may move below itself.
        let mut ancestor = parent;
        loop {
            if ancestor == id {
                return Err(Error::InvalidName);
            }
            if ancestor == ROOT {
                break;
            }
            ancestor = self.inode(ancestor)?.parent;
        }
        // Every path below the moved node stays within the limit.
        let mut total = self.path_len(parent)? + 1 + name.len();
        if inode.kind == Kind::Directory {
            total += self.deepest_below(id)?;
        }
        if total > MAX_PATH_BYTES {
            return Err(Error::InvalidName);
        }
        self.delete(Key::new(inode.parent, ENTRY, inode.entry))?;
        let entry = self.free_entry(parent, name)?;
        let mut value = [0; MAX_VALUE];
        let length = encode_entry(id, inode.kind, name, &mut value);
        self.put(Key::new(parent, ENTRY, entry), &value[..length])?;
        inode.parent = parent;
        inode.entry = entry;
        self.set_inode(id, &inode)
    }

    /// Release a reviewed historical reservation only when it has no data.
    pub fn release_empty_owner(&mut self, owner: u64) -> Result<(), Error> {
        if owner == SYSTEM_OWNER || self.committed.revision < REVISION {
            return Err(Error::Invalid);
        }
        let q = self.quota(owner)?;
        if q.records != 0 || q.used != 0 {
            return Err(Error::NotEmpty);
        }
        if q == Quota::default() {
            return Ok(());
        }
        self.transaction(|v| {
            v.privileged = true;
            v.update_quota(owner, |q| {
                *q = Quota::default();
                Ok(())
            })
        })
    }

    /// Return zero on completion, one after unlinking a descendant and two
    /// after truncating one chunk. Three means an already completed removal.
    pub fn reclaim_tenant(
        &mut self,
        name: &str,
        owner: u64,
        mut busy: impl FnMut(u64) -> bool,
    ) -> Result<u64, Error> {
        if owner == SYSTEM_OWNER || self.committed.revision < REVISION {
            return Err(Error::Invalid);
        }
        let root = match self.lookup(["tenants", name]) {
            Err(Error::NotFound) if self.quota(owner)? == Quota::default() => return Ok(3),
            other => other?,
        };
        if root.kind != Kind::Directory {
            return Err(Error::NotDirectory);
        }
        let mut current = root;
        for _ in 0..=MAX_PATH_BYTES {
            if current.owner != owner || busy(current.id) {
                return Err(Error::NotEmpty);
            }
            if current.kind == Kind::Directory
                && let Some((_, child, _)) = self.next(current.id, None, &mut [0; MAX_NAME])?
            {
                current = self.node(child)?;
                continue;
            }
            return self.transaction(|v| {
                v.privileged = true;
                if current.charged != 0 {
                    v.free_chunks(current.id, true)?;
                    return Ok(2);
                }
                v.unlink(current.id)?;
                if current.id != root.id {
                    return Ok(1);
                }
                v.update_quota(owner, |q| {
                    if q.records != 0 || q.used != 0 {
                        return Err(Error::NotEmpty);
                    }
                    *q = Quota::default();
                    Ok(())
                })?;
                Ok(0)
            });
        }
        Err(Error::TooLong)
    }

    /// Remove `id`, an empty directory or a file. The name goes in one
    /// transaction; a file's data is freed in further transactions, each
    /// within [`MAX_DIRTY`] bitmap blocks, and an interruption leaves an
    /// orphan that the next mutation finishes.
    pub fn remove(&mut self, id: u64) -> Result<(), Error> {
        self.remove_observed(id, || ())
    }

    /// Keep an observer alive for the post-unlink orphan drain only.
    pub fn remove_observed<T>(&mut self, id: u64, begin: impl FnOnce() -> T) -> Result<(), Error> {
        if id == ROOT {
            return Err(Error::InvalidName);
        }
        self.mutate(|volume| {
            volume.privileged = true;
            volume.unlink(id)
        })?;
        let _observer = begin();
        self.reap()
    }

    /// Remove the name of `id` in the open transaction, and its inode, or
    /// make it an orphan if it holds data.
    fn unlink(&mut self, id: u64) -> Result<(), Error> {
        if id == ROOT {
            return Err(Error::InvalidName);
        }
        let mut inode = self.inode(id)?;
        if inode.parent == ORPHANS {
            return Err(Error::NotFound);
        }
        if inode.kind == Kind::Directory && self.has_children(id)? {
            return Err(Error::NotEmpty);
        }
        self.delete(Key::new(inode.parent, ENTRY, inode.entry))?;
        if inode.charged == 0 {
            self.delete(Key::new(id, INODE, 0))?;
            self.inodes -= 1;
            return self.charge_record(inode.owner, -1);
        }
        inode.parent = ORPHANS;
        inode.entry = 0;
        self.set_inode(id, &inode)?;
        self.put(Key::new(ORPHANS, ORPHAN, id), &[])?;
        self.orphans = true;
        Ok(())
    }

    /// Write to file `id` and remove the files `removed` in one
    /// transaction. Their data is freed afterwards, as by [`Self::remove`].
    pub fn write_and_remove(
        &mut self,
        id: u64,
        offset: u64,
        input: &[u8],
        removed: &[u64],
    ) -> Result<usize, Error> {
        if input.len() > MAX_WRITE {
            return Err(Error::TooLong);
        }
        if removed.contains(&id) || (input.is_empty() && !removed.is_empty()) {
            return Err(Error::Invalid);
        }
        if input.is_empty() {
            self.file(id)?;
            return Ok(0);
        }
        let written = self.mutate(|volume| {
            for &file in removed {
                volume.file(file)?;
                volume.unlink(file)?;
            }
            volume.write_in(id, offset, input)
        })?;
        self.reap()?;
        Ok(written)
    }

    /// Free the data of orphaned files and drop their inodes.
    fn reap(&mut self) -> Result<(), Error> {
        while self.orphans {
            let mut value = [0; MAX_VALUE];
            let orphan = match self.seek(Key::new(ORPHANS, ORPHAN, 0), &mut value)? {
                Some((found, _)) if found.id == ORPHANS && found.kind == ORPHAN => found.offset,
                _ => {
                    self.orphans = false;
                    return Ok(());
                }
            };
            self.transaction(|volume| {
                volume.privileged = true;
                volume.free_chunks(orphan, false)
            })?;
        }
        Ok(())
    }

    /// Free chunks of orphan `id` from its last while the transaction has
    /// room, and drop the orphan once none remain.
    fn free_chunks(&mut self, id: u64, linked: bool) -> Result<(), Error> {
        let mut inode = self.inode(id)?;
        let mut value = [0; MAX_VALUE];
        loop {
            let chunks = inode.len.div_ceil(CHUNK_BYTES);
            if chunks == 0 {
                self.delete(Key::new(id, INODE, 0))?;
                self.delete(Key::new(ORPHANS, ORPHAN, id))?;
                self.inodes -= 1;
                return self.charge_record(inode.owner, -1);
            }
            let key = Key::new(id, CHUNK, chunks - 1);
            let length = self.get(key, &mut value)?.ok_or(Error::Invalid)?;
            let chunk = Chunk::decode(&value[..length], self.layout)?;
            // Each run may need a bitmap block of its own, and the tree a
            // few for its nodes.
            let runs = usize::from(value[1]);
            if self.dirty_len + runs + 4 > MAX_DIRTY {
                if self.dirty_len == 0 {
                    return Err(Error::TooLarge);
                }
                self.set_inode(id, &inode)?;
                return Ok(());
            }
            for &block in &chunk.blocks[..chunk.count] {
                self.release(block)?;
            }
            self.delete(key)?;
            self.charge(inode.owner, -(chunk.count as i64))?;
            inode.charged -= chunk.count as u64;
            inode.len = (chunks - 1) * CHUNK_BYTES;
            if linked {
                return self.set_inode(id, &inode);
            }
        }
    }

    // ---- File data ----

    fn file(&mut self, id: u64) -> Result<Inode, Error> {
        let inode = self.inode(id)?;
        if inode.kind != Kind::File {
            return Err(Error::IsDirectory);
        }
        if inode.parent == ORPHANS {
            return Err(Error::NotFound);
        }
        Ok(inode)
    }

    fn chunk(&mut self, id: u64, index: u64) -> Result<Chunk, Error> {
        let mut value = [0; MAX_VALUE];
        match self.get(Key::new(id, CHUNK, index), &mut value)? {
            Some(length) => Chunk::decode(&value[..length], self.layout),
            None => Ok(Chunk::EMPTY),
        }
    }

    fn read_data(&mut self, block: u64, sum: u32) -> Result<(), Error> {
        self.store.read(block, &mut self.buffers.data)?;
        if crc32c(&self.buffers.data) != sum {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub fn read_at(&mut self, id: u64, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        let inode = self.file(id)?;
        let offset = offset.min(inode.len);
        let length = (output.len() as u64).min(inode.len - offset) as usize;
        let mut copied = 0;
        let mut loaded = None;
        let mut chunk = Chunk::EMPTY;
        while copied < length {
            let position = offset + copied as u64;
            let index = position / CHUNK_BYTES;
            if loaded != Some(index) {
                chunk = self.chunk(id, index)?;
                loaded = Some(index);
            }
            let within = (position % CHUNK_BYTES) as usize;
            let block = within / BLOCK_BYTES;
            if block >= chunk.count {
                return Err(Error::Invalid);
            }
            self.read_data(chunk.blocks[block], chunk.sums[block])?;
            let start = within % BLOCK_BYTES;
            let count = (BLOCK_BYTES - start).min(length - copied);
            output[copied..copied + count]
                .copy_from_slice(&self.buffers.data[start..start + count]);
            copied += count;
        }
        Ok(length)
    }

    /// Replace a range or extend the file at its end, without gaps, in one
    /// transaction of at most [`MAX_WRITE`] bytes. Written blocks go to new
    /// blocks; untouched blocks keep theirs.
    pub fn write_at(&mut self, id: u64, offset: u64, input: &[u8]) -> Result<usize, Error> {
        if input.len() > MAX_WRITE {
            return Err(Error::TooLong);
        }
        if input.is_empty() {
            self.file(id)?;
            return Ok(0);
        }
        self.mutate(|volume| volume.write_in(id, offset, input))
    }

    /// Write within the open transaction.
    fn write_in(&mut self, id: u64, offset: u64, input: &[u8]) -> Result<usize, Error> {
        let mut inode = self.file(id)?;
        self.allocate_for(inode.owner)?;
        if offset > inode.len {
            return Err(Error::InvalidOffset);
        }
        let end = offset
            .checked_add(input.len() as u64)
            .filter(|&end| end <= MAX_FILE_BYTES)
            .ok_or(Error::TooLong)?;
        let length = inode.len.max(end);
        let total_blocks = length.div_ceil(BLOCK_BYTES as u64);
        let mut added = 0_i64;
        for index in offset / CHUNK_BYTES..=(end - 1) / CHUNK_BYTES {
            let old = self.chunk(id, index)?;
            let mut chunk = old;
            let first_block = index * CHUNK_BLOCKS as u64;
            chunk.count = (total_blocks - first_block).min(CHUNK_BLOCKS as u64) as usize;
            for block in 0..chunk.count {
                let start = (first_block + block as u64) * BLOCK_BYTES as u64;
                let stop = start + BLOCK_BYTES as u64;
                let (from, to) = (offset.max(start), end.min(stop));
                if from >= to {
                    continue;
                }
                let existing = block < old.count;
                if existing && (from > start || to < stop) {
                    self.read_data(old.blocks[block], old.sums[block])?;
                } else {
                    self.buffers.data = [0; BLOCK_BYTES];
                }
                let source = (from - offset) as usize..(to - offset) as usize;
                self.buffers.data[(from - start) as usize..(to - start) as usize]
                    .copy_from_slice(&input[source]);
                let address = self.allocate()?;
                self.store.write(address, &self.buffers.data)?;
                if existing {
                    self.release(old.blocks[block])?;
                } else {
                    added += 1;
                }
                chunk.blocks[block] = address;
                chunk.sums[block] = crc32c(&self.buffers.data);
            }
            let mut value = [0; MAX_VALUE];
            let length = chunk.encode(&mut value);
            self.put(Key::new(id, CHUNK, index), &value[..length])?;
        }
        inode.len = length;
        inode.charged = inode
            .charged
            .checked_add_signed(added)
            .ok_or(Error::Invalid)?;
        self.charge(inode.owner, added)?;
        self.set_inode(id, &inode)?;
        Ok(input.len())
    }

    // ---- Checking ----

    /// Walk the whole committed volume and check it: every node, record,
    /// directory link, chunk and data checksum, the owners' usage and the
    /// bitmap against the blocks referenced. `visit` sees every referenced
    /// block, so a caller can check that none is referenced twice.
    pub fn check(&mut self, mut visit: impl FnMut(u64, Use)) -> Result<Stats, Error> {
        assert!(!self.in_transaction);
        let mut stats = Stats::default();
        // Nodes: walk the tree level by level along the leaves' order.
        let mut referenced = 0_u64;
        if self.height > 0 {
            referenced += self.visit_nodes(self.root, self.height - 1, &mut visit, &mut stats)?;
        }
        // Records, in key order.
        let mut value = [0; MAX_VALUE];
        let mut key = Key::MIN;
        let mut owners_used = 0_u64;
        let mut quotas_used = 0_u64;
        let mut quota_records = 0_u64;
        let mut reserved = 0_u64;
        while let Some((found, length)) = self.seek(key, &mut value)? {
            let bytes = &value[..length];
            match found.kind {
                INODE => {
                    let inode = Inode::decode(bytes)?;
                    match inode.kind {
                        Kind::Directory => stats.directories += 1,
                        Kind::File => stats.files += 1,
                    }
                    if found.id == ROOT {
                        if inode.kind != Kind::Directory {
                            return Err(Error::Invalid);
                        }
                    } else if inode.parent == ORPHANS {
                        stats.orphans += 1;
                    } else {
                        // The entry names this inode in its parent.
                        let entry = self
                            .get(Key::new(inode.parent, ENTRY, inode.entry), &mut value)?
                            .ok_or(Error::Invalid)?;
                        if decode_entry(&value[..entry])?.0 != found.id
                            || self.inode(inode.parent)?.kind != Kind::Directory
                        {
                            return Err(Error::Invalid);
                        }
                    }
                    owners_used = owners_used
                        .checked_add(inode.charged)
                        .ok_or(Error::Invalid)?;
                    let blocks = self.check_chunks(found.id, inode, &mut visit)?;
                    stats.data_blocks += blocks;
                    referenced += blocks;
                }
                ENTRY => {
                    let (child, kind, name) = decode_entry(bytes)?;
                    if found.offset & !0xff != bucket(name) {
                        return Err(Error::Invalid);
                    }
                    let inode = self.inode(child)?;
                    if inode.parent != found.id || inode.entry != found.offset || inode.kind != kind
                    {
                        return Err(Error::Invalid);
                    }
                }
                CHUNK => {}
                QUOTA => {
                    let quota = self.quota(found.id)?;
                    quotas_used = quotas_used.checked_add(quota.used).ok_or(Error::Invalid)?;
                    quota_records = quota_records
                        .checked_add(quota.records)
                        .ok_or(Error::Invalid)?;
                    reserved = reserved
                        .checked_add(quota.reservation())
                        .ok_or(Error::Invalid)?;
                }
                ORPHAN if found.id == ORPHANS && length == 0 => {
                    if self.inode(found.offset)?.parent != ORPHANS {
                        return Err(Error::Invalid);
                    }
                }
                _ => return Err(Error::Invalid),
            }
            key = Key::new(found.id, found.kind, found.offset.wrapping_add(1));
            if found.offset == u64::MAX {
                key = Key::new(found.id, found.kind.wrapping_add(1), 0);
            }
        }
        // Revision 0 counted no records and kept no reservations.
        let counted = self.committed.revision >= 1;
        if owners_used != quotas_used
            || (counted && quota_records != self.committed.inodes)
            || (counted && reserved != self.committed.reserved)
            || stats.files + stats.directories != self.committed.inodes
            || referenced != self.committed.used
        {
            return Err(Error::Invalid);
        }
        // The bitmap marks exactly as many blocks as are referenced; with
        // `visit` the caller checks that they are the same blocks.
        let mut marked = 0;
        for index in 0..self.layout.regions {
            self.store.read(
                self.layout.region(self.slot) + index,
                &mut self.buffers.data,
            )?;
            if self.buffers.data != [0; BLOCK_BYTES]
                && (!node::sealed(&self.buffers.data)
                    || le64(&self.buffers.data, BITMAP_BYTES) != index)
            {
                return Err(Error::Invalid);
            }
            let bits = self.bits_in(index);
            marked += (0..bits)
                .filter(|&bit| self.buffers.data[bit / 8] & (1 << (bit % 8)) != 0)
                .count() as u64;
            if (bits..BITMAP_BYTES * 8)
                .any(|bit| self.buffers.data[bit / 8] & (1 << (bit % 8)) != 0)
            {
                return Err(Error::Invalid);
            }
        }
        if marked != referenced {
            return Err(Error::Invalid);
        }
        Ok(stats)
    }

    /// Whether the committed bitmap marks `block` used.
    pub fn is_used(&mut self, block: u64) -> Result<bool, Error> {
        let (index, bit) = self.bit_of(block)?;
        self.store.read(
            self.layout.region(self.slot) + index,
            &mut self.buffers.data,
        )?;
        Ok(self.buffers.data[bit / 8] & (1 << (bit % 8)) != 0)
    }

    fn visit_nodes(
        &mut self,
        address: u64,
        level: usize,
        visit: &mut impl FnMut(u64, Use),
        stats: &mut Stats,
    ) -> Result<u64, Error> {
        self.read_node(address, level, level)?;
        visit(address, Use::Node);
        stats.nodes += 1;
        let mut count = 1;
        if level > 0 {
            for index in 0..node::count(&self.buffers.path[level]) {
                // The child's subtree reuses the lower buffers, so read the
                // node again for each child.
                self.read_node(address, level, level)?;
                let child = node::child(&self.buffers.path[level], index);
                count += self.visit_nodes(child, level - 1, visit, stats)?;
            }
        }
        Ok(count)
    }

    fn check_chunks(
        &mut self,
        id: u64,
        inode: Inode,
        visit: &mut impl FnMut(u64, Use),
    ) -> Result<u64, Error> {
        let chunks = inode.len.div_ceil(CHUNK_BYTES);
        let total_blocks = inode.len.div_ceil(BLOCK_BYTES as u64);
        let mut blocks = 0;
        let mut value = [0; MAX_VALUE];
        for index in 0..chunks {
            let length = self
                .get(Key::new(id, CHUNK, index), &mut value)?
                .ok_or(Error::Invalid)?;
            let chunk = Chunk::decode(&value[..length], self.layout)?;
            let expected = (total_blocks - index * CHUNK_BLOCKS as u64).min(CHUNK_BLOCKS as u64);
            if chunk.count as u64 != expected {
                return Err(Error::Invalid);
            }
            for block in 0..chunk.count {
                self.read_data(chunk.blocks[block], chunk.sums[block])?;
                visit(chunk.blocks[block], Use::Data);
            }
            blocks += chunk.count as u64;
        }
        // No chunk lies beyond the file's end.
        if let Some((found, _)) = self.seek(Key::new(id, CHUNK, chunks), &mut value)?
            && found.id == id
            && found.kind == CHUNK
        {
            return Err(Error::Invalid);
        }
        if blocks != inode.charged {
            return Err(Error::Invalid);
        }
        Ok(blocks)
    }
}

/// The first bit below `bits` clear in both `base` and `new`.
fn first_clear(base: &Block, new: &Block, bits: usize) -> Option<usize> {
    let bytes = bits.div_ceil(8);
    for byte in 0..bytes {
        let taken = base[byte] | new[byte];
        if taken == 0xff {
            continue;
        }
        let bit = byte * 8 + (!taken).trailing_zeros() as usize;
        return (bit < bits).then_some(bit);
    }
    None
}

const _: () = assert!(MAX_NAME + 10 <= MAX_VALUE);
