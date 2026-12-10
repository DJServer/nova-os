//! The writable data volume in either format (ADR 0127).
//!
//! The VFS, the package service, the desktop settings and the host tools
//! use a data volume through [`DataVolume`], which opens a volume of format
//! version 1 ([ADR 0068]) or 2 ([ADR 0126]) and presents both with the
//! operations, nodes and errors of version 1.
//!
//! [ADR 0068]: ../../../docs/adr/0068-writable-data-vfs.md
//! [ADR 0126]: ../../../docs/adr/0126-volume-format-v2.md

use super::{
    Sector,
    block::BlockDevice,
    data::{self, Error, Kind, Node},
    v2,
};

/// A data volume's format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    V1,
    V2,
}

/// The format whose header starts with `sector`, the volume's first.
pub fn format_of(sector: &Sector) -> Option<Format> {
    if data::is_header(sector) {
        Some(Format::V1)
    } else if v2::is_header(sector) {
        Some(Format::V2)
    } else {
        None
    }
}

/// The root directory's identity in either format.
pub const ROOT: u64 = 0;

/// An open data volume. A version-2 volume borrows its working memory.
// A version-1 volume keeps its catalog inline, as it did before this
// wrapper; boxing it would need an allocator the kernel does not have here.
#[allow(clippy::large_enum_variant)]
pub enum DataVolume<'b, D> {
    V1(data::Volume<D>),
    V2(v2::Volume<'b, v2::Sectors<D>>),
}

impl<D> From<data::Volume<D>> for DataVolume<'_, D> {
    fn from(volume: data::Volume<D>) -> Self {
        Self::V1(volume)
    }
}

impl<'b, D> From<v2::Volume<'b, v2::Sectors<D>>> for DataVolume<'b, D> {
    fn from(volume: v2::Volume<'b, v2::Sectors<D>>) -> Self {
        Self::V2(volume)
    }
}

fn kind(kind: v2::Kind) -> Kind {
    match kind {
        v2::Kind::File => Kind::File,
        v2::Kind::Directory => Kind::Directory,
    }
}

fn kind_v2(kind: Kind) -> v2::Kind {
    match kind {
        Kind::File => v2::Kind::File,
        Kind::Directory => v2::Kind::Directory,
    }
}

fn node(node: v2::Node) -> Result<Node, Error> {
    Ok(Node {
        id: node.id,
        kind: kind(node.kind),
        len: usize::try_from(node.len).map_err(|_| Error::TooLong)?,
    })
}

/// A version-2 error as version 1 reports it.
pub fn error(error: v2::Error) -> Error {
    match error {
        v2::Error::Block(error) => Error::Block(error),
        v2::Error::Unformatted => Error::Unformatted,
        v2::Error::Invalid => Error::Invalid,
        v2::Error::NotFound => Error::NotFound,
        v2::Error::NotDirectory => Error::NotDirectory,
        v2::Error::IsDirectory => Error::IsDirectory,
        v2::Error::InvalidName => Error::InvalidName,
        v2::Error::InvalidOffset => Error::InvalidOffset,
        v2::Error::Exists => Error::Exists,
        v2::Error::NotEmpty => Error::NotEmpty,
        v2::Error::Full => Error::Full,
        v2::Error::TooLong | v2::Error::TooLarge => Error::TooLong,
        v2::Error::BufferTooSmall => Error::BufferTooSmall,
        v2::Error::OverQuota => Error::OverQuota,
        v2::Error::Overcommit => Error::Overcommit,
        v2::Error::OldRevision => Error::OldRevision,
    }
}

impl<'b, D: BlockDevice> DataVolume<'b, D> {
    /// The format of the volume on `disk`, if any.
    pub fn probe(disk: &mut D) -> Result<Option<Format>, Error> {
        Ok(format_of(&disk.read(0)?))
    }

    /// Open the volume on the first `sectors` sectors of `disk`. A
    /// version-2 volume uses `buffers`.
    pub fn open(mut disk: D, sectors: u64, buffers: &'b mut v2::Buffers) -> Result<Self, Error> {
        match Self::probe(&mut disk)? {
            Some(Format::V1) => data::Volume::open(disk).map(Self::V1),
            Some(Format::V2) => v2::Volume::open(v2::Sectors::new(disk, sectors), buffers)
                .map(Self::V2)
                .map_err(error),
            None => Err(Error::Unformatted),
        }
    }

    pub fn format(&self) -> Format {
        match self {
            Self::V1(_) => Format::V1,
            Self::V2(_) => Format::V2,
        }
    }

    pub fn into_disk(self) -> D {
        match self {
            Self::V1(volume) => volume.into_disk(),
            Self::V2(volume) => volume.into_store().into_inner(),
        }
    }

    pub fn generation(&self) -> u64 {
        match self {
            Self::V1(volume) => volume.generation(),
            Self::V2(volume) => volume.generation(),
        }
    }

    /// The longest file.
    pub fn max_file_bytes(&self) -> u64 {
        match self {
            Self::V1(_) => data::MAX_FILE_BYTES as u64,
            Self::V2(_) => v2::MAX_FILE_BYTES,
        }
    }

    pub fn lookup<'a>(&mut self, parts: impl IntoIterator<Item = &'a str>) -> Result<Node, Error> {
        match self {
            Self::V1(volume) => volume.lookup(parts),
            Self::V2(volume) => node(volume.lookup(parts).map_err(error)?),
        }
    }

    /// Resolve `parts` below directory `base`. A version-1 volume has only
    /// its root as a base.
    pub fn lookup_from<'a>(
        &mut self,
        base: u64,
        parts: impl IntoIterator<Item = &'a str>,
    ) -> Result<Node, Error> {
        match self {
            Self::V1(volume) if base == ROOT => volume.lookup(parts),
            Self::V1(_) => Err(Error::NotFound),
            Self::V2(volume) => node(volume.lookup_from(base, parts).map_err(error)?),
        }
    }

    /// The owner recorded for node `id`. Version 1 records no owners, so
    /// all its nodes are the system's.
    pub fn owner(&mut self, id: u64) -> Result<u64, Error> {
        match self {
            Self::V1(volume) => volume.node(id).map(|_| v2::SYSTEM_OWNER),
            Self::V2(volume) => Ok(volume.node(id).map_err(error)?.owner),
        }
    }

    /// Whether the volume records owners: only version 2 does.
    pub fn records_owners(&self) -> bool {
        matches!(self, Self::V2(_))
    }

    pub fn node(&mut self, id: u64) -> Result<Node, Error> {
        match self {
            Self::V1(volume) => volume.node(id),
            Self::V2(volume) => node(volume.node(id).map_err(error)?),
        }
    }

    /// The entry of directory `parent` after `cursor`, zero for the first:
    /// the next cursor, which is never zero, and the name's length, with the
    /// name copied to `output`.
    pub fn next(
        &mut self,
        parent: u64,
        cursor: u64,
        output: &mut [u8],
    ) -> Result<Option<(u64, usize)>, Error> {
        match self {
            Self::V1(volume) => volume.next(parent, cursor, output),
            Self::V2(volume) => {
                let after = cursor.checked_sub(1);
                Ok(volume
                    .next(parent, after, output)
                    .map_err(error)?
                    .map(|(offset, _, length)| (offset + 1, length)))
            }
        }
    }

    /// Like [`Self::next`], with the child's identity.
    pub fn next_child(
        &mut self,
        parent: u64,
        cursor: u64,
        output: &mut [u8],
    ) -> Result<Option<(u64, u64, usize)>, Error> {
        match self {
            Self::V1(volume) => Ok(volume
                .next(parent, cursor, output)?
                .map(|(id, length)| (id, id, length))),
            Self::V2(volume) => Ok(volume
                .next(parent, cursor.checked_sub(1), output)
                .map_err(error)?
                .map(|(offset, child, length)| (offset + 1, child, length))),
        }
    }

    /// Create a node owned by the system.
    pub fn create(&mut self, parent: u64, name: &str, kind: Kind) -> Result<u64, Error> {
        self.create_owned(parent, name, kind, v2::SYSTEM_OWNER)
    }

    /// Create a node owned by `owner`. Version 1 records no owners and
    /// accepts only the system's.
    pub fn create_owned(
        &mut self,
        parent: u64,
        name: &str,
        kind: Kind,
        owner: u64,
    ) -> Result<u64, Error> {
        match self {
            Self::V1(volume) if owner == v2::SYSTEM_OWNER => volume.create(parent, name, kind),
            Self::V1(_) => Err(Error::Invalid),
            Self::V2(volume) => volume
                .create(parent, name, kind_v2(kind), owner)
                .map_err(error),
        }
    }

    pub fn rename(&mut self, id: u64, parent: u64, name: &str) -> Result<(), Error> {
        match self {
            Self::V1(volume) => volume.rename(id, parent, name),
            Self::V2(volume) => volume.rename(id, parent, name).map_err(error),
        }
    }

    pub fn remove(&mut self, id: u64) -> Result<(), Error> {
        match self {
            Self::V1(volume) => volume.remove(id),
            Self::V2(volume) => volume.remove(id).map_err(error),
        }
    }

    /// The quota record of `owner`. Version 1 keeps none.
    pub fn quota(&mut self, owner: u64) -> Result<v2::Quota, Error> {
        match self {
            Self::V1(_) => Err(Error::Invalid),
            Self::V2(volume) => volume.quota(owner).map_err(error),
        }
    }

    /// Set `owner`'s data block guarantee and limit (ADR 0129).
    pub fn set_quota(&mut self, owner: u64, guarantee: u64, limit: u64) -> Result<(), Error> {
        match self {
            Self::V1(_) => Err(Error::Invalid),
            Self::V2(volume) => volume.set_quota(owner, guarantee, limit).map_err(error),
        }
    }

    /// Set the most records `owner` may hold (ADR 0129).
    pub fn set_record_limit(&mut self, owner: u64, limit: u64) -> Result<(), Error> {
        match self {
            Self::V1(_) => Err(Error::Invalid),
            Self::V2(volume) => volume.set_record_limit(owner, limit).map_err(error),
        }
    }

    /// Catalog records left; a version-2 volume has no fixed catalog.
    pub fn free_nodes(&self) -> usize {
        match self {
            Self::V1(volume) => volume.free_nodes(),
            Self::V2(_) => usize::MAX,
        }
    }

    /// Allocation units left: sectors in version 1 and blocks in version 2,
    /// less version 2's removal reserve.
    pub fn free_blocks(&self) -> usize {
        match self {
            Self::V1(volume) => volume.free_blocks(),
            Self::V2(volume) => {
                usize::try_from(volume.free_blocks().saturating_sub(v2::RESERVED_BLOCKS))
                    .unwrap_or(usize::MAX)
            }
        }
    }

    /// Allocation units that a new file of `length` bytes needs, with its
    /// metadata in version 1 and an estimate of new tree nodes in version 2.
    pub fn blocks_for_file(&self, length: usize) -> usize {
        match self {
            Self::V1(_) => data::Volume::<D>::blocks_for_file(length),
            Self::V2(_) => {
                let blocks = length.div_ceil(v2::BLOCK_BYTES);
                blocks + 4 * length.div_ceil(v2::MAX_WRITE).max(1)
            }
        }
    }

    pub fn read_at(&mut self, id: u64, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        match self {
            Self::V1(volume) => volume.read_at(id, offset, output),
            Self::V2(volume) => volume.read_at(id, offset, output).map_err(error),
        }
    }

    /// Write `input` at `offset`. Version 1 writes it in one transaction;
    /// version 2 in one per [`v2::MAX_WRITE`] bytes, so an interruption may
    /// keep a prefix of a longer write.
    pub fn write_at(&mut self, id: u64, offset: u64, input: &[u8]) -> Result<usize, Error> {
        match self {
            Self::V1(volume) => volume.write_at(id, offset, input),
            Self::V2(volume) => {
                if input.is_empty() {
                    return volume.write_at(id, offset, input).map_err(error);
                }
                let mut written = 0;
                for piece in input.chunks(v2::MAX_WRITE) {
                    written += volume
                        .write_at(id, offset + written as u64, piece)
                        .map_err(error)?;
                }
                Ok(written)
            }
        }
    }

    /// Write to file `id` and remove the files `removed` in one
    /// transaction, of at most [`v2::MAX_WRITE`] bytes in version 2.
    pub fn write_and_remove(
        &mut self,
        id: u64,
        offset: u64,
        input: &[u8],
        removed: &[u64],
    ) -> Result<usize, Error> {
        match self {
            Self::V1(volume) => volume.write_and_remove(id, offset, input, removed),
            Self::V2(volume) => volume
                .write_and_remove(id, offset, input, removed)
                .map_err(error),
        }
    }
}
