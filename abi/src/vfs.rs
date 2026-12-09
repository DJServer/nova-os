use crate::ramfs::{self, Archive, File};
use crate::storage::data;

pub const MAX_PATH: usize = 128;
pub const MAX_NAME: usize = ramfs::MAX_NAME;
pub const MAX_READ: usize = 256;
pub const MAX_WRITE: usize = 512;
pub const MAX_HANDLES: usize = 4;

pub const READ: u64 = 1;
pub const TRAVERSE: u64 = 2;
pub const WRITE: u64 = 4;
const BOOT: &str = "boot";
pub const DATA: &str = "data";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    NotFound,
    NotDirectory,
    IsDirectory,
    Denied,
    ReadOnly,
    BadHandle,
    HandlesFull,
    BufferTooSmall,
}

/// A canonical absolute path validated before any mount lookup.
#[derive(Clone, Copy, Debug)]
pub struct Path<'a>(&'a str);

impl<'a> Path<'a> {
    pub fn parse(path: &'a str) -> Result<Self, Error> {
        let rest = path.strip_prefix('/').ok_or(Error::InvalidPath)?;
        if path.len() > MAX_PATH || (!rest.is_empty() && !rest.split('/').all(ramfs::valid_name)) {
            return Err(Error::InvalidPath);
        }
        Ok(Self(rest))
    }

    pub fn is_root(self) -> bool {
        self.0.is_empty()
    }

    pub fn relative_to(self, mount: &str) -> Option<&'a str> {
        let remainder = self.0.strip_prefix(mount)?;
        if remainder.is_empty() {
            Some(remainder)
        } else {
            remainder.strip_prefix('/')
        }
    }
}

/// An absolute, canonical name understood by the existing VFS.
#[derive(Clone, Debug)]
pub struct AbsolutePath {
    bytes: [u8; MAX_PATH],
    length: usize,
}

impl Default for AbsolutePath {
    fn default() -> Self {
        let mut result = Self {
            bytes: [0; MAX_PATH],
            length: 1,
        };
        result.bytes[0] = b'/';
        result
    }
}

impl AbsolutePath {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).expect("VFS names are ASCII")
    }

    pub fn child(&self, name: &str) -> Option<Self> {
        let mut child = self.clone();
        child.append(name)?;
        Some(child)
    }

    fn append(&mut self, name: &str) -> Option<()> {
        if !ramfs::valid_name(name) {
            return None;
        }
        if self.length > 1 {
            *self.bytes.get_mut(self.length)? = b'/';
            self.length += 1;
        }
        let end = self.length + name.len();
        self.bytes
            .get_mut(self.length..end)?
            .copy_from_slice(name.as_bytes());
        self.length = end;
        Some(())
    }

    pub fn resolve(&self, input: &str) -> Option<Self> {
        let mut path = if input.starts_with('/') {
            Self::default()
        } else {
            self.clone()
        };
        for component in input.split('/') {
            match component {
                "" | "." => {}
                ".." => {
                    path.length = path.bytes[..path.length]
                        .iter()
                        .rposition(|&byte| byte == b'/')
                        .unwrap_or(0)
                        .max(1);
                }
                name => path.append(name)?,
            }
        }
        Some(path)
    }
}

/// This namespace has a synthetic root and a single immutable boot mount.
pub struct BootMount<'a>(Archive<'a>);

impl<'a> BootMount<'a> {
    pub fn parse(image: &'a [u8]) -> Result<Self, &'static str> {
        Archive::parse(image).map(Self)
    }

    /// Preserve the archive index used by the existing executable ABI.
    pub fn file(&self, index: usize) -> Option<File<'a>> {
        self.0.file(index)
    }

    pub fn files(&self) -> impl Iterator<Item = File<'a>> + '_ {
        self.0.files()
    }

    fn resolve(&'a self, path: Path<'_>) -> Result<Node<'a>, Error> {
        if path.0.is_empty() {
            return Ok(Node::Root { data: false });
        }
        let mut parts = path.0.split('/');
        if parts.next() != Some(BOOT) {
            return Err(Error::NotFound);
        }
        let Some(name) = parts.next() else {
            return Ok(Node::Boot(&self.0));
        };
        let file = self
            .0
            .files()
            .find(|file| file.name == name)
            .ok_or(Error::NotFound)?;
        if parts.next().is_some() {
            return Err(Error::NotDirectory);
        }
        Ok(Node::File(file.bytes))
    }
}

#[derive(Clone, Copy)]
enum Node<'a> {
    Root { data: bool },
    Boot(&'a Archive<'a>),
    File(&'a [u8]),
    Data(data::Node),
}

struct Open<'a> {
    id: u64,
    node: Node<'a>,
    offset: u64,
    rights: u64,
}

pub struct DataHandle<'a> {
    pub node: data::Node,
    pub cursor: &'a mut u64,
    pub rights: u64,
}

/// Separate handle rows belong to trusted task slots. IDs increase across all
/// rows and are never reused within the lifetime of this table.
pub struct Handles<'a, const OWNERS: usize> {
    entries: [[Option<Open<'a>>; MAX_HANDLES]; OWNERS],
    last_id: u64,
    data_generation: u64,
}

impl<'a, const OWNERS: usize> Handles<'a, OWNERS> {
    pub const fn new() -> Self {
        Self {
            entries: [const { [const { None }; MAX_HANDLES] }; OWNERS],
            last_id: 0,
            data_generation: 0,
        }
    }

    pub fn open(
        &mut self,
        owner: usize,
        mount: &'a BootMount<'a>,
        path: Path<'_>,
        rights: u64,
    ) -> Result<u64, Error> {
        let node = mount.resolve(path)?;
        self.insert(owner, node, rights)
    }

    pub fn open_root(&mut self, owner: usize, has_data: bool, rights: u64) -> Result<u64, Error> {
        self.insert(owner, Node::Root { data: has_data }, rights)
    }

    pub fn open_data(&mut self, owner: usize, node: data::Node, rights: u64) -> Result<u64, Error> {
        self.insert(owner, Node::Data(node), rights)
    }

    /// A recovered on-disk snapshot can reuse identities allocated by its
    /// lost successor. Revoke the mount's handles before exposing the older tree.
    pub fn observe_data_generation(&mut self, generation: u64) {
        if generation < self.data_generation {
            for entry in self.entries.iter_mut().flatten() {
                if entry
                    .as_ref()
                    .is_some_and(|entry| matches!(entry.node, Node::Data(_)))
                {
                    *entry = None;
                }
            }
        }
        self.data_generation = generation;
    }

    fn insert(&mut self, owner: usize, node: Node<'a>, rights: u64) -> Result<u64, Error> {
        if rights == 0 || rights & !(READ | TRAVERSE | WRITE) != 0 {
            return Err(Error::Denied);
        }
        if rights & WRITE != 0 && !matches!(node, Node::Data(_)) {
            return Err(Error::ReadOnly);
        }
        let directory = match node {
            Node::Root { .. } | Node::Boot(_) => true,
            Node::Data(node) => node.kind == data::Kind::Directory,
            Node::File(_) => false,
        };
        if directory && rights != TRAVERSE {
            return Err(Error::IsDirectory);
        }
        if !directory && rights & TRAVERSE != 0 {
            return Err(Error::NotDirectory);
        }
        let entry = self.entries[owner]
            .iter_mut()
            .find(|entry| entry.is_none())
            .ok_or(Error::HandlesFull)?;
        self.last_id = self.last_id.checked_add(1).ok_or(Error::HandlesFull)?;
        *entry = Some(Open {
            id: self.last_id,
            node,
            offset: 0,
            rights,
        });
        Ok(self.last_id)
    }

    pub fn read(&mut self, owner: usize, id: u64, output: &mut [u8]) -> Result<usize, Error> {
        let entry = self.entry(owner, id)?.as_mut().unwrap();
        let Node::File(bytes) = entry.node else {
            return Err(Error::IsDirectory);
        };
        let remaining = &bytes[entry.offset as usize..];
        let count = remaining.len().min(output.len()).min(MAX_READ);
        output[..count].copy_from_slice(&remaining[..count]);
        entry.offset += count as u64;
        Ok(count)
    }

    /// Return the next name, or zero at the end. A short buffer leaves the
    /// cursor and the caller's buffer unchanged.
    pub fn next(&mut self, owner: usize, id: u64, output: &mut [u8]) -> Result<usize, Error> {
        let entry = self.entry(owner, id)?.as_mut().unwrap();
        let name = match entry.node {
            Node::Root { data } => match entry.offset {
                0 => Some(BOOT),
                1 if data => Some(DATA),
                _ => None,
            },
            Node::Boot(archive) => archive.file(entry.offset as usize).map(|file| file.name),
            Node::File(_) | Node::Data(_) => return Err(Error::NotDirectory),
        };
        let Some(name) = name else {
            return Ok(0);
        };
        output
            .get_mut(..name.len())
            .ok_or(Error::BufferTooSmall)?
            .copy_from_slice(name.as_bytes());
        entry.offset += 1;
        Ok(name.len())
    }

    pub fn close(&mut self, owner: usize, id: u64) -> Result<(), Error> {
        *self.entry(owner, id)? = None;
        Ok(())
    }

    pub fn data(&mut self, owner: usize, id: u64) -> Result<Option<DataHandle<'_>>, Error> {
        let entry = self.entry(owner, id)?.as_mut().unwrap();
        Ok(match entry.node {
            Node::Data(node) => Some(DataHandle {
                node,
                cursor: &mut entry.offset,
                rights: entry.rights,
            }),
            _ => None,
        })
    }

    pub fn keeps_data_node(&self, id: u64) -> bool {
        self.entries
            .iter()
            .flatten()
            .flatten()
            .any(|entry| matches!(entry.node, Node::Data(node) if node.id == id))
    }

    pub fn retire(&mut self, owner: usize) {
        self.entries[owner].fill_with(|| None);
    }

    fn entry(&mut self, owner: usize, id: u64) -> Result<&mut Option<Open<'a>>, Error> {
        self.entries[owner]
            .iter_mut()
            .find(|entry| entry.as_ref().is_some_and(|entry| entry.id == id))
            .ok_or(Error::BadHandle)
    }
}

impl<const OWNERS: usize> Default for Handles<'_, OWNERS> {
    fn default() -> Self {
        Self::new()
    }
}
