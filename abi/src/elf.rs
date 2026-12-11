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
    /// The stack's pages, from the image's stack note; one without it.
    pub stack_pages: usize,
}

/// The note that sets a program's stack size: owner `NovaOS`, type
/// `NOTE_STACK`, and a little-endian 64-bit byte count as its descriptor.
pub const NOTE_OWNER: &[u8; 7] = b"NovaOS\0";
pub const NOTE_STACK: u32 = 1;
const PT_LOAD: u32 = 1;
const PT_NOTE: u32 = 4;

/// The note a program embeds with `nova_user::stack_size!` and a linker
/// script that places `.note.nova.stack` in a `PT_NOTE` segment.
#[repr(C, align(4))]
pub struct StackNote {
    name_size: u32,
    descriptor_size: u32,
    kind: u32,
    name: [u8; 8],
    bytes: [u32; 2],
}

impl StackNote {
    pub const fn new(bytes: u64) -> Self {
        Self {
            name_size: NOTE_OWNER.len() as u32,
            descriptor_size: 8,
            kind: NOTE_STACK,
            name: *b"NovaOS\0\0",
            bytes: [bytes as u32, (bytes >> 32) as u32],
        }
    }
}

/// The stack pages the notes in `bytes` ask for, or None without a stack
/// note. Notes are 4-byte aligned. Other owners and types are ignored.
pub fn stack_note(mut bytes: &[u8]) -> Result<Option<usize>, &'static str> {
    let invalid = "invalid ELF note";
    let mut found = None;
    while !bytes.is_empty() {
        if bytes.len() < 12 {
            return Err(invalid);
        }
        let name_size = u32::from_le_bytes(field(bytes, 0)) as usize;
        let descriptor_size = u32::from_le_bytes(field(bytes, 4)) as usize;
        let kind = u32::from_le_bytes(field(bytes, 8));
        let name_end = 12usize
            .checked_add(name_size.next_multiple_of(4))
            .ok_or(invalid)?;
        let end = name_end
            .checked_add(descriptor_size.next_multiple_of(4))
            .filter(|&end| end <= bytes.len())
            .ok_or(invalid)?;
        if bytes[12..12 + name_size] == NOTE_OWNER[..] && kind == NOTE_STACK {
            if descriptor_size != 8 || found.is_some() {
                return Err(invalid);
            }
            let size = u64::from_le_bytes(field(bytes, name_end));
            let pages = size.div_ceil(FRAME_SIZE).max(1);
            if pages > user::MAX_STACK_PAGES as u64 {
                return Err("ELF stack exceeds the stack region");
            }
            found = Some(pages as usize);
        }
        bytes = &bytes[end..];
    }
    Ok(found)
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

    /// Free window-sized ranges above the stack in the stack's leaf table.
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
        let mut stack_pages = None;
        for (index, header) in bytes[offset..table_end]
            .as_chunks::<PROGRAM_HEADER_SIZE>()
            .0
            .iter()
            .enumerate()
        {
            if u32::from_le_bytes(field(header, 0)) == PT_NOTE {
                let start = usize::try_from(u64::from_le_bytes(field(header, 8)))
                    .map_err(|_| "invalid ELF note")?;
                let size = usize::try_from(u64::from_le_bytes(field(header, 32)))
                    .map_err(|_| "invalid ELF note")?;
                let notes = start
                    .checked_add(size)
                    .and_then(|end| bytes.get(start..end))
                    .ok_or("invalid ELF note")?;
                if let Some(found) = stack_note(notes)?
                    && stack_pages.replace(found).is_some()
                {
                    return Err("invalid ELF note");
                }
                continue;
            }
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

        let elf = Self {
            entry,
            segments,
            stack_pages: stack_pages.unwrap_or(1),
        };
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
    if u32::from_le_bytes(field(header, 0)) != PT_LOAD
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
        || overlaps(base..end, user::STACK_GUARD..user::RESERVED_END)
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
