//! The desktop Terminal's command history on the writable VFS volume: one
//! fixed-size record in the system directory that only the Terminal may
//! load and replace (docs/adr/gui-terminal-history.md).
//!
//! The record is a version tag, the length of the history bytes as two
//! little-endian bytes, their FNV-1a checksum as four, and then the history:
//! command lines of `crate::text` cells, each ended by a line feed. The file
//! keeps the length of its longest history, at most `RECORD_BYTES`. A torn
//! or foreign record fails its checks and loads as an empty history.

use crate::{
    storage::{
        block::BlockDevice,
        data::{Error, Kind},
        data_volume::DataVolume,
        vfs_packages::SYSTEM,
    },
    terminal::HISTORY_BYTES,
};

pub const HISTORY_FILE: &str = "terminal-history";
const VERSION: &[u8; 7] = b"NOVAHS\x01";
const HEADER_BYTES: usize = VERSION.len() + 2 + 4;
pub const RECORD_BYTES: usize = HEADER_BYTES + HISTORY_BYTES;

/// Load the saved history into `out`, which holds `HISTORY_BYTES`, and
/// return its length. A missing history is `Error::NotFound`; a damaged one
/// is `Error::Invalid`.
pub fn load<D: BlockDevice>(
    volume: &mut DataVolume<'_, D>,
    out: &mut [u8],
) -> Result<usize, Error> {
    let node = volume.lookup([SYSTEM, HISTORY_FILE])?;
    if node.kind == Kind::File && node.len == 0 {
        return Err(Error::NotFound);
    }
    if node.kind != Kind::File
        || !(HEADER_BYTES..=RECORD_BYTES).contains(&node.len)
        || out.len() < HISTORY_BYTES
    {
        return Err(Error::Invalid);
    }
    let mut header = [0; HEADER_BYTES];
    if volume.read_at(node.id, 0, &mut header)? != HEADER_BYTES || !header.starts_with(VERSION) {
        return Err(Error::Invalid);
    }
    let length = usize::from(u16::from_le_bytes([header[7], header[8]]));
    let checksum = u32::from_le_bytes(header[9..13].try_into().expect("four bytes"));
    if HEADER_BYTES + length > node.len
        || volume.read_at(node.id, HEADER_BYTES as u64, &mut out[..length])? != length
        || !valid(&out[..length], checksum)
    {
        return Err(Error::Invalid);
    }
    Ok(length)
}

/// Replace the saved history with `bytes`.
pub fn save<D: BlockDevice>(volume: &mut DataVolume<'_, D>, bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() > HISTORY_BYTES || !valid(bytes, fnv(bytes)) {
        return Err(Error::Invalid);
    }
    let id = match volume.lookup([SYSTEM, HISTORY_FILE]) {
        Ok(node) if node.kind == Kind::File && node.len <= RECORD_BYTES => node.id,
        Err(Error::NotFound) => {
            let system = volume.lookup([SYSTEM])?;
            volume.create(system.id, HISTORY_FILE, Kind::File)?
        }
        Ok(_) => return Err(Error::Invalid),
        Err(error) => return Err(error),
    };
    // The file keeps its longest length; the header says how much counts.
    let mut header = [0; HEADER_BYTES];
    header[..VERSION.len()].copy_from_slice(VERSION);
    header[7..9].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
    header[9..13].copy_from_slice(&fnv(bytes).to_le_bytes());
    write_all(volume, id, 0, &header)?;
    write_all(volume, id, HEADER_BYTES, bytes)
}

fn write_all<D: BlockDevice>(
    volume: &mut DataVolume<'_, D>,
    id: u64,
    mut offset: usize,
    mut bytes: &[u8],
) -> Result<(), Error> {
    while !bytes.is_empty() {
        match volume.write_at(id, offset as u64, bytes)? {
            0 => return Err(Error::Invalid),
            count => {
                offset += count;
                bytes = &bytes[count..];
            }
        }
    }
    Ok(())
}

/// Whether `bytes` match `checksum` and are lines of character cells, each
/// ended by a line feed and none empty.
pub fn valid(bytes: &[u8], checksum: u32) -> bool {
    fnv(bytes) == checksum
        && bytes.last().is_none_or(|&byte| byte == b'\n')
        && !bytes.starts_with(b"\n")
        && !bytes.windows(2).any(|pair| pair == b"\n\n")
        && bytes
            .iter()
            .all(|&byte| byte == b'\n' || crate::text::is_printable(byte))
}

fn fnv(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}
