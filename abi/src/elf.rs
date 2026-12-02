use core::ops::Range;

use crate::{FRAME_SIZE, user};

const HEADER_SIZE: usize = 64;
const PROGRAM_HEADER_SIZE: usize = 56;
const PROGRAM_HEADER_COUNT: usize = 2;
pub const MAX_FILE_SIZE: usize = 16 * 1024;

/// The supported static x86_64 user image, with one text page and one data page.
pub struct UserElf<'a> {
    pub entry: u64,
    pub text: &'a [u8],
    pub data: &'a [u8],
    pub bss_bytes: usize,
}

impl<'a> UserElf<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if !(HEADER_SIZE..=MAX_FILE_SIZE).contains(&bytes.len())
            || !bytes.starts_with(b"\x7fELF\x02\x01\x01")
            || u16::from_le_bytes(field(bytes, 16)) != 2
            || u16::from_le_bytes(field(bytes, 18)) != 62
            || u32::from_le_bytes(field(bytes, 20)) != 1
            || usize::from(u16::from_le_bytes(field(bytes, 52))) != HEADER_SIZE
            || usize::from(u16::from_le_bytes(field(bytes, 54))) != PROGRAM_HEADER_SIZE
            || usize::from(u16::from_le_bytes(field(bytes, 56))) != PROGRAM_HEADER_COUNT
        {
            return Err("unsupported ELF header");
        }
        let entry = u64::from_le_bytes(field(bytes, 24));
        let offset = usize::try_from(u64::from_le_bytes(field(bytes, 32)))
            .map_err(|_| "invalid ELF program header table")?;
        let table_end = offset
            .checked_add(PROGRAM_HEADER_SIZE * PROGRAM_HEADER_COUNT)
            .filter(|&end| offset >= HEADER_SIZE && end <= bytes.len())
            .ok_or("invalid ELF program header table")?;
        let (text_header, data_header) = bytes[offset..table_end].split_at(PROGRAM_HEADER_SIZE);
        let (text, _) = segment(text_header, user::TEXT_BASE, 5, table_end, bytes.len())?;
        let (data, bss_bytes) = segment(data_header, user::DATA_BASE, 6, table_end, bytes.len())?;
        if text.end > data.start {
            return Err("overlapping or unordered ELF file ranges");
        }
        if !(user::TEXT_BASE..user::TEXT_BASE + text.len() as u64).contains(&entry) {
            return Err("ELF entry lies outside file-backed text");
        }
        Ok(Self {
            entry,
            text: &bytes[text],
            data: &bytes[data],
            bss_bytes,
        })
    }
}

fn segment(
    header: &[u8],
    base: u64,
    permissions: u32,
    table_end: usize,
    file_size: usize,
) -> Result<(Range<usize>, usize), &'static str> {
    let size = u64::from_le_bytes(field(header, 32));
    let memory_size = u64::from_le_bytes(field(header, 40));
    if u32::from_le_bytes(field(header, 0)) != 1
        || u32::from_le_bytes(field(header, 4)) != permissions
        || u64::from_le_bytes(field(header, 16)) != base
        || u64::from_le_bytes(field(header, 48)) != FRAME_SIZE
        || !(1..=FRAME_SIZE).contains(&memory_size)
        || size > memory_size
    {
        return Err("unsupported ELF load segment");
    }
    let offset = usize::try_from(u64::from_le_bytes(field(header, 8)))
        .map_err(|_| "ELF segment lies outside the file")?;
    let end = offset
        .checked_add(size as usize)
        .filter(|&end| {
            offset >= table_end && end <= file_size && offset.is_multiple_of(FRAME_SIZE as usize)
        })
        .ok_or("ELF segment lies outside the file or is misaligned")?;
    Ok((offset..end, (memory_size - size) as usize))
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    bytes[offset..offset + N].try_into().unwrap()
}
