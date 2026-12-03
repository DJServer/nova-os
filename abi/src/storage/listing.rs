use crate::ramfs::{MAX_NAME, valid_name};

use super::files::{MAX_FILES, MAX_SAVED_FILE_TEXT, PackedDirectory};

const ENTRY_HEADER: usize = 3;
pub const MAX_LIST_BYTES: usize = MAX_FILES * (ENTRY_HEADER + MAX_NAME);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub size: usize,
}

/// A single, self-contained view of the saved-file directory.
pub struct Listing {
    bytes: [u8; MAX_LIST_BYTES],
    length: usize,
}

impl Listing {
    pub fn from_directory<const N: usize>(directory: &PackedDirectory<N>) -> Self {
        let mut bytes = [0; MAX_LIST_BYTES];
        let mut position = 0;
        for file in directory.files() {
            let name = file.name().as_bytes();
            let start = position + ENTRY_HEADER;
            let end = start + name.len();
            bytes[position] = name.len() as u8;
            bytes[position + 1..start].copy_from_slice(&(file.text().len() as u16).to_le_bytes());
            bytes[start..end].copy_from_slice(name);
            position = end;
        }
        Self {
            bytes,
            length: position,
        }
    }

    pub fn decode(bytes: [u8; MAX_LIST_BYTES], length: usize) -> Option<Self> {
        let mut rest = bytes.get(..length)?;
        for _ in 0..MAX_FILES {
            if rest.is_empty() {
                break;
            }
            (_, rest) = entry(rest)?;
        }
        rest.is_empty().then_some(Self { bytes, length })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        let mut rest = self.as_bytes();
        core::iter::from_fn(move || {
            let (item, next) = entry(rest)?;
            rest = next;
            Some(item)
        })
    }
}

fn entry(bytes: &[u8]) -> Option<(Entry<'_>, &[u8])> {
    let (header, tail) = bytes.split_first_chunk::<ENTRY_HEADER>()?;
    let size = usize::from(u16::from_le_bytes([header[1], header[2]]));
    if !(1..=MAX_SAVED_FILE_TEXT).contains(&size) {
        return None;
    }
    let (name, rest) = tail.split_at_checked(usize::from(header[0]))?;
    let name = core::str::from_utf8(name)
        .ok()
        .filter(|name| valid_name(name))?;
    Some((Entry { name, size }, rest))
}
