//! Signed package repository index format. Verify the envelope before parsing.

use crate::package::{MAX_PACKAGE_SIZE, Version, valid_name};

pub const MAGIC: &str = "NOVA-REPO-1\n";
pub const TIMED_MAGIC: &str = "NOVA-REPO-2\n";
pub const MAX_VALIDITY_SECONDS: u64 = 7 * 24 * 60 * 60;
pub const SIGNATURE_BYTES: usize = 64;
pub const MAX_ENTRIES: usize = 16;
pub const MAX_INDEX_BYTES: usize = 2048;

#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub version: Version,
    pub size: usize,
    pub digest: [u8; 32],
}

#[derive(Clone, Copy)]
pub struct Validity {
    pub from: u64,
    pub until: u64,
}

impl Validity {
    pub fn parse(from: &str, until: &str) -> Result<Self, &'static str> {
        let from = from
            .parse::<u64>()
            .map_err(|_| "invalid repository timestamp")?;
        let until = until
            .parse::<u64>()
            .map_err(|_| "invalid repository timestamp")?;
        if !until
            .checked_sub(from)
            .is_some_and(|span| (1..=MAX_VALIDITY_SECONDS).contains(&span))
        {
            return Err("repository validity must span between one second and seven days");
        }
        Ok(Self { from, until })
    }

    pub fn check(self, now: u64) -> Result<(), &'static str> {
        if now < self.from {
            return Err("repository index is not yet valid");
        }
        if now >= self.until {
            return Err("repository index has expired");
        }
        Ok(())
    }
}

pub struct Index<'a> {
    pub validity: Option<Validity>,
    entries: [Option<Entry<'a>>; MAX_ENTRIES],
}

impl<'a> Index<'a> {
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> + '_ {
        self.entries.iter().copied().flatten()
    }
}

pub fn parse_index(bytes: &[u8]) -> Result<Index<'_>, &'static str> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err("repository index is too long");
    }
    let text = core::str::from_utf8(bytes).map_err(|_| "invalid repository index encoding")?;
    let (validity, index) = if let Some(index) = text.strip_prefix(TIMED_MAGIC) {
        let (window, rows) = index
            .split_once('\n')
            .ok_or("missing repository validity")?;
        let (from, until) = window
            .split_once(' ')
            .ok_or("invalid repository validity")?;
        (Some(Validity::parse(from, until)?), rows)
    } else {
        (
            None,
            text.strip_prefix(MAGIC)
                .ok_or("invalid repository index header")?,
        )
    };
    let rows = index
        .strip_suffix('\n')
        .ok_or("incomplete repository index")?;
    let mut entries: [Option<Entry<'_>>; MAX_ENTRIES] = [None; MAX_ENTRIES];
    for (length, row) in rows.split('\n').enumerate() {
        let mut fields = row.split(' ');
        let name = fields
            .next()
            .filter(|name| valid_name(name))
            .ok_or("invalid index package name")?;
        let version = fields
            .next()
            .ok_or("missing index version")?
            .parse()
            .map_err(|_| "invalid index version")?;
        let size: usize = fields
            .next()
            .ok_or("missing index size")?
            .parse()
            .map_err(|_| "invalid index size")?;
        let digest = decode_digest(fields.next().ok_or("missing index SHA-256")?)?;
        if fields.next().is_some()
            || !(1..=MAX_PACKAGE_SIZE).contains(&size)
            || length == MAX_ENTRIES
            || entries[..length]
                .last()
                .and_then(Option::as_ref)
                .is_some_and(|prior| (prior.name, prior.version) >= (name, version))
        {
            return Err("invalid or unsorted repository index entry");
        }
        entries[length] = Some(Entry {
            name,
            version,
            size,
            digest,
        });
    }
    Ok(Index { validity, entries })
}

fn decode_digest(value: &str) -> Result<[u8; 32], &'static str> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid repository SHA-256");
    }
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * index..2 * index + 2], 16)
            .map_err(|_| "invalid repository SHA-256")?;
    }
    Ok(digest)
}
