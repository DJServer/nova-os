use core::ops::Range;

use crate::{FRAME_SIZE, user};

const HEADER_SIZE: usize = 64;
const PROGRAM_HEADER_SIZE: usize = 56;
pub const MAX_SEGMENTS: usize = 8;
pub const MAX_FILE_SIZE: usize = 320 * 1024;
/// The most pages an image may need that hold file bytes or are shared from
/// the kernel's template: every page of a read-only or executable segment
/// and the file-backed pages of a writable one. Segments cover disjoint file
/// ranges, so the file size bounds them, with a partial page per segment.
/// The zero-filled tail of a writable segment is not among them: only the
/// task's domain quota bounds it (ADR 0107).
pub const MAX_IMAGE_PAGES: usize = MAX_FILE_SIZE / FRAME_SIZE as usize + MAX_SEGMENTS;
const MIN_LOAD_ADDRESS: u64 = 0x1_0000;
pub const USER_END: u64 = 1 << 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    ReadOnly,
    Execute,
    Write,
}

#[derive(Clone, Copy)]
pub struct Segment<'a> {
    pub base: u64,
    pub bytes: &'a [u8],
    pub memory_bytes: usize,
    pub permission: Permission,
}

impl Segment<'_> {
    pub fn pages(&self) -> usize {
        self.memory_bytes.div_ceil(FRAME_SIZE as usize)
    }

    pub fn page_end(&self) -> u64 {
        self.base + self.pages() as u64 * FRAME_SIZE
    }

    /// The pages that hold file bytes or are shared: all of a read-only or
    /// executable segment, and the file-backed head of a writable one.
    pub fn image_pages(&self) -> usize {
        if self.permission == Permission::Write {
            self.bytes.len().div_ceil(FRAME_SIZE as usize)
        } else {
            self.pages()
        }
    }

    /// The zero-filled pages after a writable segment's file bytes, which
    /// a task maps from frames of its own (ADR 0107).
    pub fn zero_pages(&self) -> usize {
        self.pages() - self.image_pages()
    }

    /// The first zero-filled page.
    pub fn zero_base(&self) -> u64 {
        self.base + self.image_pages() as u64 * FRAME_SIZE
    }
}

pub struct UserElf<'a> {
    pub entry: u64,
    segments: [Option<Segment<'a>>; MAX_SEGMENTS],
}

impl<'a> UserElf<'a> {
    pub fn segments(&self) -> impl Iterator<Item = Segment<'a>> + '_ {
        self.segments.iter().copied().flatten()
    }

    /// The task's shared-buffer window: the first free range above the
    /// stack in the stack's leaf table. The heap has its own region since
    /// ADR 0106.
    pub fn shared_base(&self) -> Option<u64> {
        self.free_ranges().next()
    }

    /// Free 64 KiB ranges above the stack in the stack's leaf table.
    fn free_ranges(&self) -> impl Iterator<Item = u64> + '_ {
        let span = user::SMALL_PAGE_TABLE_SPAN;
        let table_end = (user::STACK_BASE & !(span - 1)) + span;
        let range_bytes = crate::buffers::WINDOW_PAGES * FRAME_SIZE as usize;
        (user::STACK_TOP..table_end)
            .step_by(range_bytes)
            .take_while(move |&base| base + range_bytes as u64 <= table_end)
            .filter(move |&base| {
                !self.segments().any(|segment| {
                    overlaps(
                        base..base + range_bytes as u64,
                        segment.base..segment.page_end(),
                    )
                })
            })
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if !(HEADER_SIZE..=MAX_FILE_SIZE).contains(&bytes.len())
            || !bytes.starts_with(b"\x7fELF\x02\x01\x01")
            || u16::from_le_bytes(field(bytes, 16)) != 2
            || u16::from_le_bytes(field(bytes, 18)) != 62
            || u32::from_le_bytes(field(bytes, 20)) != 1
            || usize::from(u16::from_le_bytes(field(bytes, 52))) != HEADER_SIZE
            || usize::from(u16::from_le_bytes(field(bytes, 54))) != PROGRAM_HEADER_SIZE
        {
            return Err("unsupported ELF header");
        }
        let entry = u64::from_le_bytes(field(bytes, 24));
        let count = usize::from(u16::from_le_bytes(field(bytes, 56)));
        if !(1..=MAX_SEGMENTS).contains(&count) {
            return Err("unsupported ELF program header count");
        }
        let offset = usize::try_from(u64::from_le_bytes(field(bytes, 32)))
            .map_err(|_| "invalid ELF program header table")?;
        let table_end = offset
            .checked_add(PROGRAM_HEADER_SIZE * count)
            .filter(|&end| offset >= HEADER_SIZE && end <= bytes.len())
            .ok_or("invalid ELF program header table")?;

        let mut segments: [Option<Segment<'a>>; MAX_SEGMENTS] = [None; MAX_SEGMENTS];
        let mut extents = [const { 0..0 }; MAX_SEGMENTS];
        let mut pages = 0;
        for (index, header) in bytes[offset..table_end]
            .as_chunks::<PROGRAM_HEADER_SIZE>()
            .0
            .iter()
            .enumerate()
        {
            let (segment, extent) = segment(header, bytes, table_end)?;
            if segments[..index].iter().flatten().any(|prior| {
                overlaps(
                    segment.base..segment.page_end(),
                    prior.base..prior.page_end(),
                )
            }) || (!extent.is_empty()
                && extents[..index].iter().any(|prior| {
                    !prior.is_empty() && overlaps(extent.start..extent.end, prior.start..prior.end)
                }))
            {
                return Err("overlapping ELF segments");
            }
            pages += segment.image_pages();
            if pages > MAX_IMAGE_PAGES {
                return Err("ELF exceeds the image page budget");
            }
            segments[index] = Some(segment);
            extents[index] = extent;
        }

        let elf = Self { entry, segments };
        if !elf.segments().any(|segment| {
            segment.permission == Permission::Execute
                && (segment.base..segment.base + segment.bytes.len() as u64).contains(&entry)
        }) {
            return Err("ELF entry lies outside file-backed executable pages");
        }
        Ok(elf)
    }
}

fn segment<'a>(
    header: &[u8],
    bytes: &'a [u8],
    table_end: usize,
) -> Result<(Segment<'a>, Range<usize>), &'static str> {
    let permission = match u32::from_le_bytes(field(header, 4)) {
        4 => Permission::ReadOnly,
        5 => Permission::Execute,
        6 => Permission::Write,
        _ => return Err("unsupported ELF segment permissions"),
    };
    let offset = u64::from_le_bytes(field(header, 8));
    let base = u64::from_le_bytes(field(header, 16));
    let size = u64::from_le_bytes(field(header, 32));
    let memory = u64::from_le_bytes(field(header, 40));
    let align = u64::from_le_bytes(field(header, 48));
    if u32::from_le_bytes(field(header, 0)) != 1
        || !(MIN_LOAD_ADDRESS..USER_END).contains(&base)
        || !base.is_multiple_of(FRAME_SIZE)
        || !offset.is_multiple_of(FRAME_SIZE)
        || (align > 1 && (!align.is_power_of_two() || base % align != offset % align))
        || !(1..USER_END).contains(&memory)
        || size > memory
    {
        return Err("unsupported ELF load segment");
    }

    let end = base + memory.div_ceil(FRAME_SIZE) * FRAME_SIZE;
    let heap_end = user::HEAP_BASE + user::HEAP_REGION_PAGES as u64 * FRAME_SIZE;
    if end > USER_END
        || overlaps(base..end, user::STACK_GUARD..user::STACK_TOP)
        || overlaps(base..end, user::HEAP_BASE..heap_end)
    {
        return Err("ELF load segment overlaps reserved virtual memory");
    }
    let start = usize::try_from(offset).map_err(|_| "ELF segment lies outside the file")?;
    let end = start
        .checked_add(size as usize)
        .filter(|&end| (size == 0 || start >= table_end) && end <= bytes.len())
        .ok_or("ELF segment lies outside the file")?;
    Ok((
        Segment {
            base,
            bytes: &bytes[start..end],
            memory_bytes: memory as usize,
            permission,
        },
        start..end,
    ))
}

fn overlaps<T: Ord>(left: Range<T>, right: Range<T>) -> bool {
    left.start < right.end && right.start < left.end
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    bytes[offset..offset + N].try_into().unwrap()
}
