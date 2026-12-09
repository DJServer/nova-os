//! Bounded terminal input, output and path handling shared with host tests.

use crate::{keyboard::NavigationKey, ramfs, vfs::MAX_PATH};

pub const LINE_BYTES: usize = MAX_PATH + 8;
pub const COLUMNS: usize = 100;

pub struct Input {
    bytes: [u8; LINE_BYTES],
    length: usize,
    caret: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            bytes: [0; LINE_BYTES],
            length: 0,
            caret: 0,
        }
    }
}

impl Input {
    pub fn text(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn clear(&mut self) {
        self.length = 0;
        self.caret = 0;
    }

    pub fn key(&mut self, byte: u8) -> bool {
        match byte {
            b' '..=b'~' if self.length < LINE_BYTES => {
                self.bytes
                    .copy_within(self.caret..self.length, self.caret + 1);
                self.bytes[self.caret] = byte;
                self.length += 1;
                self.caret += 1;
            }
            8 | 0x7f if self.caret > 0 => {
                self.caret -= 1;
                self.delete();
            }
            _ => return false,
        }
        true
    }

    pub fn navigate(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;

        let next = match key {
            Left => self.caret.saturating_sub(1),
            Right => (self.caret + 1).min(self.length),
            Home => 0,
            End => self.length,
            Delete if self.caret < self.length => {
                self.delete();
                return true;
            }
            _ => return false,
        };
        core::mem::replace(&mut self.caret, next) != next
    }

    fn delete(&mut self) {
        self.bytes
            .copy_within(self.caret + 1..self.length, self.caret);
        self.length -= 1;
    }
}

/// A circular byte transcript whose rows wrap at the current viewport width.
pub struct Transcript<'a> {
    bytes: &'a mut [u8],
    first: usize,
    length: usize,
}

impl<'a> Transcript<'a> {
    pub fn new(bytes: &'a mut [u8]) -> Self {
        assert!(!bytes.is_empty());
        Self {
            bytes,
            first: 0,
            length: 0,
        }
    }

    pub fn clear(&mut self) {
        self.first = 0;
        self.length = 0;
    }

    pub fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match byte {
                b'\r' => {}
                b'\t' => {
                    for _ in 0..4 {
                        self.push(b' ');
                    }
                }
                b' '..=b'~' | b'\n' => self.push(byte),
                _ => self.push(b'?'),
            }
        }
    }

    fn push(&mut self, byte: u8) {
        let capacity = self.bytes.len();
        let index = (self.first + self.length) % capacity;
        self.bytes[index] = byte;
        if self.length == capacity {
            self.first = (self.first + 1) % capacity;
        } else {
            self.length += 1;
        }
    }

    fn byte(&self, index: usize) -> Option<u8> {
        (index < self.length).then(|| self.bytes[(self.first + index) % self.bytes.len()])
    }

    pub fn rows(&self, columns: usize) -> impl Iterator<Item = Row> + '_ {
        let columns = columns.clamp(1, COLUMNS);
        let mut index = 0;
        core::iter::from_fn(move || {
            self.byte(index)?;
            let mut row = Row {
                bytes: [b' '; COLUMNS],
                length: 0,
            };
            while let Some(byte) = self.byte(index) {
                if byte == b'\n' {
                    index += 1;
                    break;
                }
                if row.length == columns {
                    break;
                }
                row.bytes[row.length] = byte;
                row.length += 1;
                index += 1;
            }
            Some(row)
        })
    }
}

pub struct Row {
    bytes: [u8; COLUMNS],
    length: usize,
}

impl Row {
    pub fn text(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
}

/// An absolute, canonical name understood by the existing VFS.
#[derive(Clone, Debug)]
pub struct Path {
    bytes: [u8; MAX_PATH],
    length: usize,
}

impl Default for Path {
    fn default() -> Self {
        let mut result = Self {
            bytes: [0; MAX_PATH],
            length: 1,
        };
        result.bytes[0] = b'/';
        result
    }
}

impl Path {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).expect("VFS names are ASCII")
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
                name if ramfs::valid_name(name) => {
                    if path.length > 1 {
                        *path.bytes.get_mut(path.length)? = b'/';
                        path.length += 1;
                    }
                    let end = path.length + name.len();
                    path.bytes
                        .get_mut(path.length..end)?
                        .copy_from_slice(name.as_bytes());
                    path.length = end;
                }
                _ => return None,
            }
        }
        Some(path)
    }
}
