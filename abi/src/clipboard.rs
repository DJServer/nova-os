//! The desktop clipboard: UTF-8 text that the focused window copied, kept by
//! the desktop server and given only to the focused window. Windows reach it
//! through the mailbox of their surface buffer (`crate::surface`). See
//! docs/adr/gui-clipboard.md.

use crate::surface::{CLIP_CHUNK_BYTES, ClipRequest, ClipStatus, Surface};

/// The most bytes the clipboard holds.
pub const CAPACITY: usize = 16 * 1024;

/// What a served request did, for the server's log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Served {
    /// A copy finished and replaced the clipboard with this many bytes.
    Copied(usize),
    /// A paste read the last chunk of a clipboard of this many bytes.
    Pasted(usize),
    /// Another chunk, or a refused request.
    Chunk,
}

/// The server's clipboard. One buffer holds the clipboard while the other
/// takes a copy in progress, so a failed copy leaves the clipboard intact.
pub struct Store {
    buffers: [[u8; CAPACITY]; 2],
    lengths: [usize; 2],
    active: usize,
    /// The window whose copy fills the other buffer.
    writer: Option<usize>,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    pub const fn new() -> Self {
        Self {
            buffers: [[0; CAPACITY]; 2],
            lengths: [0; 2],
            active: 0,
            writer: None,
        }
    }

    /// The clipboard's text.
    pub fn text(&self) -> &[u8] {
        &self.buffers[self.active][..self.lengths[self.active]]
    }

    /// Drop a copy that `window` has in progress, when it closes.
    pub fn forget(&mut self, window: usize) {
        if self.writer == Some(window) {
            self.writer = None;
        }
    }

    /// Answer a new request in `window`'s mailbox. `seen` holds the last
    /// request word the server took from that window; a request is new when
    /// its word differs. Only the focused window may copy or paste.
    pub fn serve(
        &mut self,
        surface: &Surface<'_>,
        window: usize,
        focused: bool,
        seen: &mut u32,
    ) -> Option<Served> {
        let (word, request) = surface.clip_request();
        if word == *seen {
            return None;
        }
        *seen = word;
        let (status, served) = match request {
            _ if !focused => {
                self.forget(window);
                (ClipStatus::Denied, Served::Chunk)
            }
            None => (ClipStatus::Invalid, Served::Chunk),
            Some(ClipRequest::Put {
                length,
                first,
                last,
            }) => self.put(surface, window, length, first, last),
            Some(ClipRequest::Get { offset }) => {
                let text = self.text();
                let Some(rest) = text.get(offset..) else {
                    surface.clip_answer(word, ClipStatus::Invalid, &[], true);
                    return Some(Served::Chunk);
                };
                let chunk = &rest[..rest.len().min(CLIP_CHUNK_BYTES)];
                let last = chunk.len() == rest.len();
                surface.clip_answer(word, ClipStatus::Done, chunk, last);
                return Some(if last {
                    Served::Pasted(text.len())
                } else {
                    Served::Chunk
                });
            }
        };
        surface.clip_answer(word, status, &[], true);
        Some(served)
    }

    fn put(
        &mut self,
        surface: &Surface<'_>,
        window: usize,
        length: usize,
        first: bool,
        last: bool,
    ) -> (ClipStatus, Served) {
        let other = 1 - self.active;
        if first {
            self.writer = Some(window);
            self.lengths[other] = 0;
        } else if self.writer != Some(window) {
            return (ClipStatus::Invalid, Served::Chunk);
        }
        let start = self.lengths[other];
        if start + length > CAPACITY {
            self.writer = None;
            return (ClipStatus::Full, Served::Chunk);
        }
        surface.clip_data(&mut self.buffers[other][start..start + length]);
        self.lengths[other] = start + length;
        if !last {
            return (ClipStatus::Done, Served::Chunk);
        }
        self.writer = None;
        self.active = other;
        (ClipStatus::Done, Served::Copied(self.lengths[other]))
    }
}
