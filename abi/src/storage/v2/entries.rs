//! Stable V2 directory key hashing and entry codec.
use super::*;

/// The directory-entry bucket of a name: its 56-bit hash, with eight low
/// bits for up to 255 colliding names. An entry's offset is thus below
/// 2^64 − 1, so a cursor of the offset plus one never overflows.
pub(super) fn bucket(name: &str) -> u64 {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    hash & !0xff
}

pub(super) fn encode_entry(
    child: u64,
    kind: Kind,
    name: &str,
    output: &mut [u8; MAX_VALUE],
) -> usize {
    put64(output, 0, child);
    output[8] = match kind {
        Kind::File => 1,
        Kind::Directory => 2,
    };
    output[9] = name.len() as u8;
    output[10..10 + name.len()].copy_from_slice(name.as_bytes());
    10 + name.len()
}

pub(super) fn decode_entry(bytes: &[u8]) -> Result<(u64, Kind, &str), Error> {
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
