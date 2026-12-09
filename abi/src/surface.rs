//! Client surfaces: the layout and protocol of a shared buffer between the
//! desktop server and one client. See ADR 0086 and ADR 0087.
//!
//! The server owns the buffer and grants it read-write to the client. The
//! buffer starts with a header of 32-bit words, followed by the pixels as
//! 0xRRGGBB words, row by row. Both sides access every word atomically, so a
//! hostile peer can corrupt a frame but cannot cause undefined behavior.
//!
//! - **Version.** Before the grant, the server writes the protocol word and
//!   the surface size. A client that finds another protocol word or size
//!   must not use the buffer.
//! - **Presentation.** The client draws only while `PRESENTED` equals
//!   `ACKNOWLEDGED`. It then increments `PRESENTED` with release ordering.
//!   The server sees the new value with acquire ordering, copies the pixels
//!   and stores the value in `ACKNOWLEDGED` with release ordering. A copied
//!   frame is therefore never torn by a well-behaved client.
//! - **Events.** The server writes encoded [`Event`]s into a ring and
//!   advances `EVENT_HEAD`. The client consumes them in order and advances
//!   `EVENT_TAIL`. The server drops an event when the ring is full.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::{FRAME_SIZE, keyboard::NavigationKey, paint::Canvas};

/// Pages in one surface buffer.
pub const PAGES: u64 = 4;
pub const WIDTH: usize = 96;
pub const HEIGHT: usize = 40;

/// The protocol this module implements.
pub const VERSION: u32 = 4;
/// "NS" in the high half of the protocol word, the version in the low half.
pub const PROTOCOL: u32 = 0x4e53 << 16 | VERSION;

/// Header word indices.
pub const PRESENTED: usize = 0;
pub const ACKNOWLEDGED: usize = 1;
pub const EVENT_HEAD: usize = 2;
pub const EVENT_TAIL: usize = 3;
/// The protocol word.
pub const PROTOCOL_WORD: usize = 4;
/// Width in bits 15–0 and height in bits 31–16.
pub const SIZE_WORD: usize = 5;
/// First word of the event ring, one event per word.
pub const EVENT_RING: usize = 8;
pub const EVENTS: usize = 16;
/// Index of the first pixel word.
pub const PIXELS: usize = 32;
/// Words a surface buffer must hold.
pub const WORDS: usize = PIXELS + WIDTH * HEIGHT;

const _: () = assert!(EVENT_RING + EVENTS <= PIXELS);
const _: () = assert!((WORDS * 4) as u64 <= PAGES * FRAME_SIZE);

/// The size word for this module's surfaces.
pub const SIZE: u32 = (HEIGHT as u32) << 16 | WIDTH as u32;

/// An input event for a client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// A key byte: printable ASCII, Carriage Return or Backspace.
    Key(u8),
    /// A navigation or forward-delete key.
    Navigation(NavigationKey),
    /// The client's window gained (true) or lost (false) the focus.
    Focus(bool),
    /// A primary-button press at a surface pixel.
    Press { x: u16, y: u16 },
    /// The pointer moved to another surface pixel while a press on this
    /// surface holds it. Points off the surface are clamped to its edge.
    Move { x: u16, y: u16 },
    /// The primary button was released, ending the press, at a surface pixel
    /// clamped like a move.
    Release { x: u16, y: u16 },
    /// The ungrabbed pointer is over a visible pixel of this surface.
    Hover { x: u16, y: u16 },
    /// The pointer left the surface or the compositor began a grab.
    Leave,
}

const KEY: u32 = 1;
const FOCUS: u32 = 2;
const PRESS: u32 = 3;
const MOVE: u32 = 4;
const RELEASE: u32 = 5;
const HOVER: u32 = 6;
const LEAVE: u32 = 7;
const NAVIGATION: u32 = 8;
const COORDINATE: u32 = 0xfff;

impl Event {
    /// The kind in bits 31–28. A key carries its byte or navigation code
    /// in bits 7–0, a focus
    /// change its state in bit 0. Pointer positions use X in bits 23–12
    /// and Y in bits 11–0. Leave has no payload.
    pub fn encode(self) -> u32 {
        let point = |kind: u32, x: u16, y: u16| {
            kind << 28 | (u32::from(x) & COORDINATE) << 12 | u32::from(y) & COORDINATE
        };
        match self {
            Self::Key(byte) => KEY << 28 | u32::from(byte),
            Self::Navigation(key) => NAVIGATION << 28 | u32::from(key as u8),
            Self::Focus(gained) => FOCUS << 28 | u32::from(gained),
            Self::Press { x, y } => point(PRESS, x, y),
            Self::Move { x, y } => point(MOVE, x, y),
            Self::Release { x, y } => point(RELEASE, x, y),
            Self::Hover { x, y } => point(HOVER, x, y),
            Self::Leave => LEAVE << 28,
        }
    }

    /// Return `None` for an unknown kind or stray bits.
    pub fn decode(word: u32) -> Option<Self> {
        let payload = word & 0x0fff_ffff;
        match word >> 28 {
            KEY if payload <= 0xff => Some(Self::Key(payload as u8)),
            NAVIGATION if payload <= 0xff => {
                NavigationKey::decode(payload as u8).map(Self::Navigation)
            }
            FOCUS if payload <= 1 => Some(Self::Focus(payload == 1)),
            LEAVE if payload == 0 => Some(Self::Leave),
            kind @ (PRESS | MOVE | RELEASE | HOVER) if payload >> 24 == 0 => {
                let (x, y) = ((payload >> 12) as u16, (payload & COORDINATE) as u16);
                Some(match kind {
                    PRESS => Self::Press { x, y },
                    MOVE => Self::Move { x, y },
                    RELEASE => Self::Release { x, y },
                    _ => Self::Hover { x, y },
                })
            }
            _ => None,
        }
    }
}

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

    /// Server: write the protocol word and the size before the grant.
    pub fn initialize(&self) {
        self.words[SIZE_WORD].store(SIZE, Ordering::Relaxed);
        self.words[PROTOCOL_WORD].store(PROTOCOL, Ordering::Release);
    }

    /// Client: whether the server speaks this protocol at this size.
    pub fn compatible(&self) -> bool {
        self.words[PROTOCOL_WORD].load(Ordering::Acquire) == PROTOCOL
            && self.words[SIZE_WORD].load(Ordering::Relaxed) == SIZE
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

    /// Client: take the next event word the server sent and decode it.
    /// `Some(None)` is a word this protocol does not know.
    pub fn next_event(&self) -> Option<Option<Event>> {
        let tail = self.words[EVENT_TAIL].load(Ordering::Relaxed);
        if tail == self.words[EVENT_HEAD].load(Ordering::Acquire) {
            return None;
        }
        let word = self.words[event_word(tail)].load(Ordering::Relaxed);
        self.words[EVENT_TAIL].store(tail.wrapping_add(1), Ordering::Release);
        Some(Event::decode(word))
    }

    /// Server: the client's latest frame number.
    pub fn presented(&self) -> u32 {
        self.words[PRESENTED].load(Ordering::Acquire)
    }

    /// Server: release the client to draw after copying `frame`.
    pub fn acknowledge(&self, frame: u32) {
        self.words[ACKNOWLEDGED].store(frame, Ordering::Release);
    }

    /// Server: queue low-priority input only when no event is pending.
    pub fn send_event_if_idle(&self, event: Event) -> bool {
        let head = self.words[EVENT_HEAD].load(Ordering::Relaxed);
        if head != self.words[EVENT_TAIL].load(Ordering::Acquire) {
            return false;
        }
        self.publish_event(head, event);
        true
    }

    /// Server: queue an event for the client. Return false when the ring is
    /// full.
    pub fn send_event(&self, event: Event) -> bool {
        let head = self.words[EVENT_HEAD].load(Ordering::Relaxed);
        if !ring_has_room(head, self.words[EVENT_TAIL].load(Ordering::Acquire)) {
            return false;
        }
        self.publish_event(head, event);
        true
    }

    fn publish_event(&self, head: u32, event: Event) {
        self.words[event_word(head)].store(event.encode(), Ordering::Relaxed);
        self.words[EVENT_HEAD].store(head.wrapping_add(1), Ordering::Release);
    }
}

/// Whether a ring with these counters can take another event. A client that
/// writes a tail ahead of the head only makes the ring look full.
pub fn ring_has_room(head: u32, tail: u32) -> bool {
    head.wrapping_sub(tail) < EVENTS as u32
}

/// The ring word for an event sequence number.
pub fn event_word(sequence: u32) -> usize {
    EVENT_RING + sequence as usize % EVENTS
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
