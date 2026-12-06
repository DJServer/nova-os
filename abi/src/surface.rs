//! Client surfaces: the layout and protocol of a shared buffer between the
//! desktop server and one client. See ADR 0086.
//!
//! The server owns the buffer and grants it read-write to the client. The
//! buffer starts with a header of 32-bit words, followed by the pixels as
//! 0xRRGGBB words, row by row. Both sides access every word atomically, so a
//! hostile peer can corrupt a frame but cannot cause undefined behavior.
//!
//! - **Presentation.** The client draws only while `PRESENTED` equals
//!   `ACKNOWLEDGED`. It then increments `PRESENTED` with release ordering.
//!   The server sees the new value with acquire ordering, copies the pixels
//!   and stores the value in `ACKNOWLEDGED` with release ordering. A copied
//!   frame is therefore never torn by a well-behaved client.
//! - **Keys.** The server writes key bytes into a ring and advances
//!   `KEY_HEAD`. The client consumes them in order and advances `KEY_TAIL`.
//!   The server drops a key when the ring is full.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::{FRAME_SIZE, paint::Canvas};

/// Pages in one surface buffer.
pub const PAGES: u64 = 4;
pub const WIDTH: usize = 96;
pub const HEIGHT: usize = 40;

/// Header word indices.
pub const PRESENTED: usize = 0;
pub const ACKNOWLEDGED: usize = 1;
pub const KEY_HEAD: usize = 2;
pub const KEY_TAIL: usize = 3;
/// First word of the key ring, one byte per word.
pub const KEY_RING: usize = 4;
pub const KEYS: usize = 16;
/// Index of the first pixel word.
pub const PIXELS: usize = 32;
/// Words a surface buffer must hold.
pub const WORDS: usize = PIXELS + WIDTH * HEIGHT;

const _: () = assert!(KEY_RING + KEYS <= PIXELS);
const _: () = assert!((WORDS * 4) as u64 <= PAGES * FRAME_SIZE);

/// A source of pixels for composition.
pub trait Image {
    fn pixel(&self, x: usize, y: usize) -> u32;
}

impl Image for [u32; WIDTH * HEIGHT] {
    fn pixel(&self, x: usize, y: usize) -> u32 {
        self[y * WIDTH + x]
    }
}

impl Image for [AtomicU32; WIDTH * HEIGHT] {
    fn pixel(&self, x: usize, y: usize) -> u32 {
        self[y * WIDTH + x].load(Ordering::Relaxed)
    }
}

/// One side's view of a surface buffer.
#[derive(Clone, Copy)]
pub struct Surface<'a> {
    words: &'a [AtomicU32],
}

impl<'a> Surface<'a> {
    /// Return `None` when the buffer is too small.
    pub fn new(words: &'a [AtomicU32]) -> Option<Self> {
        (words.len() >= WORDS).then_some(Self { words })
    }

    pub fn pixels(&self) -> &'a [AtomicU32] {
        &self.words[PIXELS..WORDS]
    }

    /// A canvas over the pixels, for the client.
    pub fn canvas(&self) -> SurfaceCanvas<'a> {
        SurfaceCanvas(self.pixels())
    }

    /// Client: whether the server has taken the last frame.
    pub fn may_draw(&self) -> bool {
        self.words[PRESENTED].load(Ordering::Acquire)
            == self.words[ACKNOWLEDGED].load(Ordering::Acquire)
    }

    /// Client: publish the pixels drawn since the last frame and return the
    /// new frame number.
    pub fn present(&self) -> u32 {
        self.words[PRESENTED]
            .fetch_add(1, Ordering::Release)
            .wrapping_add(1)
    }

    /// Client: take the next key the server sent.
    pub fn next_key(&self) -> Option<u8> {
        let tail = self.words[KEY_TAIL].load(Ordering::Relaxed);
        if tail == self.words[KEY_HEAD].load(Ordering::Acquire) {
            return None;
        }
        let byte = self.words[key_word(tail)].load(Ordering::Relaxed) as u8;
        self.words[KEY_TAIL].store(tail.wrapping_add(1), Ordering::Release);
        Some(byte)
    }

    /// Server: the client's latest frame number.
    pub fn presented(&self) -> u32 {
        self.words[PRESENTED].load(Ordering::Acquire)
    }

    /// Server: release the client to draw after copying `frame`.
    pub fn acknowledge(&self, frame: u32) {
        self.words[ACKNOWLEDGED].store(frame, Ordering::Release);
    }

    /// Server: queue a key for the client. Return false when the ring is full.
    pub fn send_key(&self, byte: u8) -> bool {
        let head = self.words[KEY_HEAD].load(Ordering::Relaxed);
        if !ring_has_room(head, self.words[KEY_TAIL].load(Ordering::Acquire)) {
            return false;
        }
        self.words[key_word(head)].store(u32::from(byte), Ordering::Relaxed);
        self.words[KEY_HEAD].store(head.wrapping_add(1), Ordering::Release);
        true
    }
}

/// Whether a ring with these counters can take another key. A client that
/// writes a tail ahead of the head only makes the ring look full.
pub fn ring_has_room(head: u32, tail: u32) -> bool {
    head.wrapping_sub(tail) < KEYS as u32
}

/// The ring word for a key sequence number.
pub fn key_word(sequence: u32) -> usize {
    KEY_RING + sequence as usize % KEYS
}

/// The surface's pixels as a canvas clipped to the surface.
pub struct SurfaceCanvas<'a>(&'a [AtomicU32]);

impl Canvas for SurfaceCanvas<'_> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let right = x.saturating_add(width).min(WIDTH);
        let bottom = y.saturating_add(height).min(HEIGHT);
        for row in y..bottom {
            for column in x..right {
                self.0[row * WIDTH + column].store(rgb, Ordering::Relaxed);
            }
        }
    }
}
