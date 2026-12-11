//! Revocable shared buffers: rights, sizes and the per-task mapping window.
//!
//! A supervisor owns each buffer and maps it read-write. It can grant a child
//! read-only or read-write access, which maps the same frames into the child,
//! and revoke that access again. See ADR 0083. The kernel keeps each
//! buffer's record in kernel object memory, up to
//! [`MAX_BUFFERS`](crate::objects::MAX_BUFFERS) at once (ADR 0101).

/// The largest buffer, in 4 KiB pages.
pub const MAX_PAGES: usize = 4;
/// Pages in each task's shared window, which holds the buffers it can access:
/// enough for the desktop server's surface of every window
/// (docs/adr/kernel-task-pool.md).
pub const WINDOW_PAGES: usize = 64;
/// Grant rights. Write access requires read access.
pub const READ: u64 = 1;
pub const WRITE: u64 = 2;

/// Whether a grant with these rights is writable, or `None` for invalid rights.
pub const fn writable(rights: u64) -> Option<bool> {
    match rights {
        READ => Some(false),
        0b11 => Some(true),
        _ => None,
    }
}

/// A valid buffer size in pages.
pub fn pages(value: u64) -> Option<usize> {
    usize::try_from(value)
        .ok()
        .filter(|pages| (1..=MAX_PAGES).contains(pages))
}

/// The detail word a grantee's query returns: rights in bits 8 and 9 and
/// the size in pages below them.
pub const fn detail(pages: usize, writable: bool) -> u64 {
    let rights = if writable { READ | WRITE } else { READ };
    rights << 8 | pages as u64
}

/// The pages of one task's shared window that hold a mapping, one bit each.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Window(u64);

const _: () = assert!(WINDOW_PAGES == u64::BITS as usize);
const _: () = assert!(crate::desktop::WINDOWS * MAX_PAGES <= WINDOW_PAGES);

impl Window {
    pub const fn new() -> Self {
        Self(0)
    }

    /// Reserve the first free run of `pages` pages and return its first page.
    pub fn reserve(&mut self, pages: usize) -> Option<usize> {
        if !(1..=WINDOW_PAGES).contains(&pages) {
            return None;
        }
        let run = Self::run(0, pages);
        let first = (0..=WINDOW_PAGES - pages).find(|&first| self.0 & (run << first) == 0)?;
        self.0 |= run << first;
        Some(first)
    }

    /// Release a run that `reserve` returned. Refuse a run that is not fully
    /// reserved.
    pub fn release(&mut self, first: usize, pages: usize) -> bool {
        if pages == 0
            || first
                .checked_add(pages)
                .is_none_or(|end| end > WINDOW_PAGES)
        {
            return false;
        }
        let run = Self::run(first, pages);
        if self.0 & run != run {
            return false;
        }
        self.0 &= !run;
        true
    }

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    fn run(first: usize, pages: usize) -> u64 {
        (u64::MAX >> (WINDOW_PAGES - pages)) << first
    }
}
