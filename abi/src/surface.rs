//! Client surfaces: the layout and protocol of a shared buffer between the
//! desktop server and one client. See ADR 0086 and ADR 0087.
//!
//! The server owns the buffer and grants it read-write to the client. The
//! buffer starts with a header of 32-bit words, followed by raster pixels
//! or a bounded list of drawing commands. Both sides access every word atomically, so a
//! hostile peer can corrupt a frame but cannot cause undefined behavior.
//!
//! - **Version.** Before the grant, the server writes the protocol word and
//!   the format and initial extent. A client validates the header before use.
//! - **Presentation.** The client draws only while `PRESENTED` equals
//!   `ACKNOWLEDGED`. It then increments `PRESENTED` with release ordering.
//!   The server sees the new value with acquire ordering, copies the payload
//!   and stores the value in `ACKNOWLEDGED` with release ordering. A copied
//!   frame is therefore never torn by a well-behaved client.
//!   A client may prepare a separate private frame while waiting for that
//!   acknowledgement.
//! - **Events.** The server writes encoded [`Event`]s into a ring and
//!   advances `EVENT_HEAD`. The client consumes them in order and advances
//!   `EVENT_TAIL`. The server drops an event when the ring is full.
//! - **Close.** If both peers opt in, the server can request a clean exit
//!   through a dedicated word independently of the input ring.
//! - **Opening.** A client can publish optional window metadata with its
//!   first frame. The server remains in charge of the drawable extent.
//! - **Clipboard.** After the payload, a mailbox carries one clipboard
//!   request at a time from the client and the server's reply: a chunk of
//!   text to copy, or a chunk of the clipboard to paste. Older clients
//!   leave it zero, which is no request. See docs/adr/gui-clipboard.md.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::{
    FRAME_SIZE,
    desktop::Rect,
    keyboard::NavigationKey,
    paint::{Canvas, Clip, draw_text},
};

/// Pages in one surface buffer.
pub const PAGES: u64 = 4;
pub const WIDTH: usize = 96;
pub const HEIGHT: usize = 40;

/// The protocol this module implements.
pub const VERSION: u32 = 6;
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
/// Extent paired with the current presentation number.
pub const FRAME_SIZE_WORD: usize = 6;
pub const FORMAT_WORD: usize = 7;
/// First word of the event ring, one event per word.
pub const EVENT_RING: usize = 8;
pub const EVENTS: usize = 16;
const CLOSE_SERVER: usize = 24;
const CLOSE_CLIENT: usize = 25;
const CLOSE_SUPPORTED: u32 = 1;
const CLOSE_REQUESTED: u32 = 2;
/// Optional preferred initial extent, encoded like the drawable extent.
pub const OPEN_EXTENT_WORD: usize = 26;
/// First word of the zero-padded, little-endian opening title.
pub const OPEN_TITLE_WORD: usize = 27;
const TITLE_WORDS: usize = 5;
const TITLE_BYTES: usize = TITLE_WORDS * 4;
/// Index of the first pixel word.
pub const PIXELS: usize = 32;
/// Words a surface buffer must hold.
pub const PAYLOAD_WORDS: usize = WIDTH * HEIGHT;
/// The clipboard mailbox follows the payload.
pub const CLIPBOARD: usize = PIXELS + PAYLOAD_WORDS;
/// Client: the request sequence in bits 31–4 and its operation in 3–0.
const CLIP_REQUEST: usize = CLIPBOARD;
/// Client: a put's length and flags, or a get's byte offset.
const CLIP_ARGUMENT: usize = CLIPBOARD + 1;
/// Server: the answered request sequence in bits 31–4, its status in 3–0.
const CLIP_REPLY: usize = CLIPBOARD + 2;
/// Server: a get's chunk length, and `CLIP_LAST`.
const CLIP_RESULT: usize = CLIPBOARD + 3;
const CLIP_DATA: usize = CLIPBOARD + 4;
/// Bytes one clipboard request carries.
pub const CLIP_CHUNK_BYTES: usize = 768;
const CLIP_CHUNK_WORDS: usize = CLIP_CHUNK_BYTES / 4;
const CLIP_PUT: u32 = 1;
const CLIP_GET: u32 = 2;
const CLIP_FIRST: u32 = 1 << 16;
const CLIP_LAST: u32 = 1 << 17;
const CLIP_LENGTH: u32 = 0xffff;
/// Words a surface buffer must hold.
pub const WORDS: usize = CLIP_DATA + CLIP_CHUNK_WORDS;
/// Each drawing command takes three words.
pub const MAX_COMMANDS: usize = (PAYLOAD_WORDS - 1) / 3;
const RGB: u32 = 0xff_ffff;
const TEXT_COMMAND: u32 = 1 << 24;
const TEXT_GLYPHS: usize = 4;

const _: () = assert!(
    EVENT_RING + EVENTS <= CLOSE_SERVER
        && CLOSE_CLIENT < OPEN_EXTENT_WORD
        && OPEN_EXTENT_WORD < OPEN_TITLE_WORD
        && OPEN_TITLE_WORD + TITLE_WORDS <= PIXELS
);
const _: () = assert!((WORDS * 4) as u64 <= PAGES * FRAME_SIZE);

/// A nonempty surface extent that fits the 12-bit pointer event coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    width: u16,
    height: u16,
}

pub const RASTER_EXTENT: Extent = Extent {
    width: WIDTH as u16,
    height: HEIGHT as u16,
};

impl Extent {
    pub const MAX_DIMENSION: usize = COORDINATE as usize;

    pub fn new(width: usize, height: usize) -> Option<Self> {
        if !(1..=COORDINATE as usize).contains(&width)
            || !(1..=COORDINATE as usize).contains(&height)
        {
            return None;
        }
        Some(Self {
            width: width as u16,
            height: height as u16,
        })
    }

    pub fn size(self) -> (usize, usize) {
        (usize::from(self.width), usize::from(self.height))
    }

    fn encode(self) -> u32 {
        u32::from(self.height) << 16 | u32::from(self.width)
    }

    fn decode(word: u32) -> Option<Self> {
        Self::new((word & 0xffff) as usize, (word >> 16) as usize)
    }
}

/// The optional parameters a client supplies when opening its window.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowOptions {
    pub title: Option<WindowTitle>,
    pub preferred_extent: Option<Extent>,
}

/// A nonblank title of up to 20 printable ASCII bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowTitle([u8; TITLE_BYTES]);

impl WindowTitle {
    pub fn new(title: &str) -> Option<Self> {
        let text = title.as_bytes();
        if text.len() > TITLE_BYTES || !Self::valid_text(text) {
            return None;
        }
        let mut bytes = [0; TITLE_BYTES];
        bytes[..text.len()].copy_from_slice(text);
        Some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        let end = self
            .0
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(TITLE_BYTES);
        &self.0[..end]
    }

    fn decode(bytes: [u8; TITLE_BYTES]) -> Option<Self> {
        let title = Self(bytes);
        let text = title.as_bytes();
        (Self::valid_text(text) && bytes[text.len()..].iter().all(|&byte| byte == 0))
            .then_some(title)
    }

    fn valid_text(text: &[u8]) -> bool {
        text.iter().any(|&byte| byte != b' ')
            && text.iter().all(|byte| (b' '..=b'~').contains(byte))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Raster,
    Commands(Extent),
}

impl Layout {
    pub fn extent(self) -> Extent {
        match self {
            Self::Raster => RASTER_EXTENT,
            Self::Commands(extent) => extent,
        }
    }
}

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
    /// Apply a compositor resize before painting the next frame.
    Resize(Extent),
    /// The wheel turned over a surface pixel without a press: notches toward
    /// the user (scroll down) are positive, from -8 to 7.
    Wheel { x: u16, y: u16, delta: i8 },
}

const KEY: u32 = 1;
const FOCUS: u32 = 2;
const PRESS: u32 = 3;
const MOVE: u32 = 4;
const RELEASE: u32 = 5;
const HOVER: u32 = 6;
const LEAVE: u32 = 7;
const NAVIGATION: u32 = 8;
const RESIZE: u32 = 9;
const WHEEL: u32 = 10;
const COORDINATE: u32 = 0xfff;

impl Event {
    /// The kind in bits 31–28. A key carries its byte or navigation code
    /// in bits 7–0, a focus
    /// change its state in bit 0. Pointer positions use X in bits 23–12
    /// and Y in bits 11–0; a wheel event adds its notches, clamped to
    /// -8..=7, as four-bit two's complement in bits 27–24. Leave has no
    /// payload.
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
            Self::Resize(extent) => point(RESIZE, extent.width, extent.height),
            Self::Wheel { x, y, delta } => {
                point(WHEEL, x, y) | (delta.clamp(-8, 7) as u8 as u32 & 0xf) << 24
            }
        }
    }

    /// Return `None` for an unknown kind or stray bits.
    pub fn decode(word: u32) -> Option<Self> {
        let payload = word & 0x0fff_ffff;
        match word >> 28 {
            KEY if payload <= 0xff => Some(Self::Key(payload as u8)),
            NAVIGATION if payload <= 0xff => NavigationKey::decode(payload as u8)
                .filter(|key| !key.compositor_only())
                .map(Self::Navigation),
            FOCUS if payload <= 1 => Some(Self::Focus(payload == 1)),
            LEAVE if payload == 0 => Some(Self::Leave),
            RESIZE if payload >> 24 == 0 => {
                Extent::new((payload >> 12) as usize, (payload & COORDINATE) as usize)
                    .map(Self::Resize)
            }
            WHEEL => {
                let notches = (payload >> 24) as u8;
                let delta = ((notches << 4) as i8) >> 4;
                (delta != 0).then_some(Self::Wheel {
                    x: ((payload >> 12) & COORDINATE) as u16,
                    y: (payload & COORDINATE) as u16,
                    delta,
                })
            }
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

/// A clipboard request in a surface's mailbox.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipRequest {
    /// Copy: a chunk of UTF-8 text. The first chunk starts new text, and the
    /// last one makes it the clipboard.
    Put {
        length: usize,
        first: bool,
        last: bool,
    },
    /// Paste: the clipboard's bytes from `offset`.
    Get { offset: usize },
}

/// The server's answer to a clipboard request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipStatus {
    Done = 1,
    /// Only the focused window may use the clipboard.
    Denied = 2,
    /// A malformed request, or a put that did not follow its first chunk.
    Invalid = 3,
    /// The text is larger than the clipboard.
    Full = 4,
}

impl ClipStatus {
    fn decode(code: u32) -> Option<Self> {
        Some(match code {
            1 => Self::Done,
            2 => Self::Denied,
            3 => Self::Invalid,
            4 => Self::Full,
            _ => return None,
        })
    }
}

/// A clipboard reply the client received.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipReply {
    pub status: ClipStatus,
    /// Bytes of a get's chunk in the mailbox.
    pub length: usize,
    /// A get's chunk ends the clipboard.
    pub last: bool,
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

    fn payload(&self) -> &'a [AtomicU32] {
        &self.words[PIXELS..CLIPBOARD]
    }

    /// A canvas over this frame's payload, for the client.
    pub fn canvas(&self, layout: Layout) -> SurfaceCanvas<'a> {
        SurfaceCanvas::new(self.payload(), layout)
    }

    /// Server: write the protocol and initial layout before the grant.
    pub fn initialize(&self, layout: Layout) {
        self.words[SIZE_WORD].store(layout.extent().encode(), Ordering::Relaxed);
        self.words[FORMAT_WORD].store(
            u32::from(matches!(layout, Layout::Commands(_))),
            Ordering::Relaxed,
        );
        self.words[CLOSE_SERVER].store(CLOSE_SUPPORTED, Ordering::Relaxed);
        self.words[PROTOCOL_WORD].store(PROTOCOL, Ordering::Release);
    }

    /// Client: validate the version, format and initial extent.
    pub fn initial_layout(&self) -> Option<Layout> {
        if self.words[PROTOCOL_WORD].load(Ordering::Acquire) != PROTOCOL {
            return None;
        }
        let extent = Extent::decode(self.words[SIZE_WORD].load(Ordering::Relaxed))?;
        match self.words[FORMAT_WORD].load(Ordering::Relaxed) {
            0 if extent == RASTER_EXTENT => Some(Layout::Raster),
            1 => Some(Layout::Commands(extent)),
            _ => None,
        }
    }

    /// Client: opt in to the server's close notification if it is offered.
    pub fn accept_close_notification(&self) -> bool {
        if self.words[CLOSE_SERVER].load(Ordering::Acquire) != CLOSE_SUPPORTED {
            return false;
        }
        self.words[CLOSE_CLIENT].store(CLOSE_SUPPORTED, Ordering::Release);
        true
    }

    /// Server: whether the client can receive a close notification.
    pub fn accepts_close_notification(&self) -> bool {
        self.words[CLOSE_CLIENT].load(Ordering::Acquire) == CLOSE_SUPPORTED
    }

    /// Server: request that an opted-in client release its own resources and exit.
    pub fn request_close(&self) {
        self.words[CLOSE_SERVER].store(CLOSE_REQUESTED, Ordering::Release);
    }

    /// Client: check the latched request independently of pending input.
    pub fn close_requested(&self) -> bool {
        self.words[CLOSE_SERVER].load(Ordering::Acquire) == CLOSE_REQUESTED
    }

    /// Client: supply opening parameters before publishing the first frame.
    pub fn set_window_options(&self, options: WindowOptions) {
        self.words[OPEN_EXTENT_WORD].store(
            options.preferred_extent.map_or(0, Extent::encode),
            Ordering::Relaxed,
        );
        let title = options.title.map_or([0; TITLE_BYTES], |title| title.0);
        for (offset, bytes) in title.as_chunks::<4>().0.iter().enumerate() {
            self.words[OPEN_TITLE_WORD + offset]
                .store(u32::from_le_bytes(*bytes), Ordering::Relaxed);
        }
    }

    /// Server: snapshot and validate the opening parameters of an acquired frame.
    pub fn window_options(&self) -> WindowOptions {
        let mut title = [0; TITLE_BYTES];
        for (offset, bytes) in title.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *bytes = self.words[OPEN_TITLE_WORD + offset]
                .load(Ordering::Relaxed)
                .to_le_bytes();
        }
        WindowOptions {
            title: WindowTitle::decode(title),
            preferred_extent: Extent::decode(self.words[OPEN_EXTENT_WORD].load(Ordering::Relaxed)),
        }
    }

    /// Copy an acquired frame to server-owned storage before releasing it.
    /// Counts and dimensions from the client are untrusted.
    pub fn copy_frame(&self, layout: Layout, target: &[AtomicU32; PAYLOAD_WORDS]) -> Option<Frame> {
        let extent = Extent::decode(self.words[FRAME_SIZE_WORD].load(Ordering::Relaxed))?;
        let count = match layout {
            Layout::Raster if extent == RASTER_EXTENT => PAYLOAD_WORDS,
            Layout::Raster => return None,
            Layout::Commands(expected) => {
                let count = self.payload()[0].load(Ordering::Relaxed) as usize;
                if extent != expected || count > MAX_COMMANDS {
                    return None;
                }
                1 + count * 3
            }
        };
        for (copy, source) in target[..count].iter().zip(self.payload()) {
            copy.store(source.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        Some(Frame {
            layout,
            words: count,
        })
    }

    /// Client: whether the server has taken the last frame.
    pub fn may_draw(&self) -> bool {
        self.words[PRESENTED].load(Ordering::Acquire)
            == self.words[ACKNOWLEDGED].load(Ordering::Acquire)
    }

    /// Client: publish the pixels drawn since the last frame and return the
    /// new frame number.
    pub fn present(&self, canvas: SurfaceCanvas<'_>) -> u32 {
        self.publish(&canvas)
    }

    /// Copy a private frame into the shared surface and publish it if the
    /// previous frame has been acknowledged. Leave the surface intact if busy.
    pub fn try_present_buffered(&self, canvas: &SurfaceCanvas<'_>) -> Option<u32> {
        if !self.may_draw() {
            return None;
        }
        let range = match canvas.layout {
            Layout::Raster => 0..PAYLOAD_WORDS,
            Layout::Commands(_) => 1..1 + canvas.commands * 3,
        };
        for (target, source) in self.payload()[range.clone()]
            .iter()
            .zip(&canvas.words[range])
        {
            target.store(source.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        Some(self.publish(canvas))
    }

    fn publish(&self, canvas: &SurfaceCanvas<'_>) -> u32 {
        if matches!(canvas.layout, Layout::Commands(_)) {
            self.payload()[0].store(canvas.commands as u32, Ordering::Relaxed);
        }
        self.words[FRAME_SIZE_WORD].store(canvas.layout.extent().encode(), Ordering::Relaxed);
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

    /// Client: ask the server to take `bytes`, at most `CLIP_CHUNK_BYTES`,
    /// as the next chunk of copied text. `sequence` must differ from the
    /// previous request's and fit in 28 bits.
    pub fn clip_put(&self, sequence: u32, bytes: &[u8], first: bool, last: bool) {
        let length = bytes.len().min(CLIP_CHUNK_BYTES);
        self.write_clip_data(&bytes[..length]);
        let flags = if first { CLIP_FIRST } else { 0 } | if last { CLIP_LAST } else { 0 };
        self.words[CLIP_ARGUMENT].store(length as u32 | flags, Ordering::Relaxed);
        self.words[CLIP_REQUEST].store(sequence << 4 | CLIP_PUT, Ordering::Release);
    }

    /// Client: ask for the clipboard's bytes from `offset`.
    pub fn clip_get(&self, sequence: u32, offset: usize) {
        self.words[CLIP_ARGUMENT].store(offset as u32, Ordering::Relaxed);
        self.words[CLIP_REQUEST].store(sequence << 4 | CLIP_GET, Ordering::Release);
    }

    /// Client: the server's reply to request `sequence`, once it came.
    pub fn clip_reply(&self, sequence: u32) -> Option<ClipReply> {
        let reply = self.words[CLIP_REPLY].load(Ordering::Acquire);
        if reply >> 4 != sequence & 0x0fff_ffff {
            return None;
        }
        let result = self.words[CLIP_RESULT].load(Ordering::Relaxed);
        Some(ClipReply {
            status: ClipStatus::decode(reply & 0xf).unwrap_or(ClipStatus::Invalid),
            length: ((result & CLIP_LENGTH) as usize).min(CLIP_CHUNK_BYTES),
            last: result & CLIP_LAST != 0,
        })
    }

    /// Copy the mailbox's first `out.len()` bytes, at most a chunk.
    pub fn clip_data(&self, out: &mut [u8]) {
        for (index, byte) in out.iter_mut().take(CLIP_CHUNK_BYTES).enumerate() {
            let word = self.words[CLIP_DATA + index / 4].load(Ordering::Relaxed);
            *byte = (word >> (index % 4 * 8)) as u8;
        }
    }

    fn write_clip_data(&self, bytes: &[u8]) {
        for (index, chunk) in bytes.chunks(4).enumerate() {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.words[CLIP_DATA + index].store(u32::from_le_bytes(word), Ordering::Relaxed);
        }
    }

    /// Server: the raw request word, which changes with each new request,
    /// and its decoding. `None` in the second place is a malformed request.
    pub fn clip_request(&self) -> (u32, Option<ClipRequest>) {
        let word = self.words[CLIP_REQUEST].load(Ordering::Acquire);
        let argument = self.words[CLIP_ARGUMENT].load(Ordering::Relaxed);
        let request = match word & 0xf {
            CLIP_PUT
                if argument & !(CLIP_LENGTH | CLIP_FIRST | CLIP_LAST) == 0
                    && (argument & CLIP_LENGTH) as usize <= CLIP_CHUNK_BYTES =>
            {
                Some(ClipRequest::Put {
                    length: (argument & CLIP_LENGTH) as usize,
                    first: argument & CLIP_FIRST != 0,
                    last: argument & CLIP_LAST != 0,
                })
            }
            CLIP_GET => Some(ClipRequest::Get {
                offset: argument as usize,
            }),
            _ => None,
        };
        (word, request)
    }

    /// Server: answer the request whose word is `request`, with a get's
    /// chunk in `data`.
    pub fn clip_answer(&self, request: u32, status: ClipStatus, data: &[u8], last: bool) {
        let length = data.len().min(CLIP_CHUNK_BYTES);
        self.write_clip_data(&data[..length]);
        let flag = if last { CLIP_LAST } else { 0 };
        self.words[CLIP_RESULT].store(length as u32 | flag, Ordering::Relaxed);
        self.words[CLIP_REPLY].store(request & !0xf | status as u32, Ordering::Release);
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

/// The compositor's validated snapshot metadata.
#[derive(Clone, Copy)]
pub struct Frame {
    layout: Layout,
    words: usize,
}

impl Frame {
    pub fn extent(self) -> Extent {
        self.layout.extent()
    }

    /// Paint a command snapshot in logical pixels at the given scale.
    pub fn paint_commands(
        self,
        words: &[AtomicU32; PAYLOAD_WORDS],
        canvas: &mut Clip<'_, impl Canvas>,
        left: usize,
        top: usize,
        scale: usize,
    ) {
        let Layout::Commands(extent) = self.layout else {
            return;
        };
        let (width, height) = extent.size();
        let viewport = Rect::new(left, top, width * scale, height * scale);
        let area = canvas.area().intersect(viewport);
        let mut clip = Clip::new(canvas, area);
        let (commands, tail) = words[1..self.words].as_chunks::<3>();
        debug_assert!(tail.is_empty());
        for command in commands {
            let origin = command[0].load(Ordering::Relaxed);
            let data = command[1].load(Ordering::Relaxed);
            let color = command[2].load(Ordering::Relaxed);
            let (x, y) = ((origin & 0xffff) as usize, (origin >> 16) as usize);
            if x >= width || y >= height {
                continue;
            }
            let (x, y) = (left + x * scale, top + y * scale);
            match color & !RGB {
                0 => {
                    let (w, h) = ((data & 0xffff) as usize, (data >> 16) as usize);
                    clip.fill_rect(x, y, w * scale, h * scale, color);
                }
                TEXT_COMMAND
                    if !Rect::new(x, y, TEXT_GLYPHS * 6 * scale, 7 * scale)
                        .intersect(area)
                        .is_empty() =>
                {
                    draw_text(&mut clip, x, y, scale, color & RGB, &data.to_le_bytes());
                }
                _ => {}
            }
        }
    }
}

/// The surface payload as a canvas clipped to its logical extent.
pub struct SurfaceCanvas<'a> {
    words: &'a [AtomicU32],
    layout: Layout,
    commands: usize,
}

impl<'a> SurfaceCanvas<'a> {
    fn new(words: &'a [AtomicU32], layout: Layout) -> Self {
        Self {
            words,
            layout,
            commands: 0,
        }
    }

    /// Start a frame on caller-owned, private storage.
    pub fn buffered(words: &'a [AtomicU32; PAYLOAD_WORDS], layout: Layout) -> Self {
        if layout == Layout::Raster {
            for word in words {
                word.store(0, Ordering::Relaxed);
            }
        }
        Self::new(words, layout)
    }

    /// Draw fixed-size text. Command surfaces store up to four glyphs per word.
    pub fn text(&mut self, x: usize, y: usize, rgb: u32, text: &[u8]) {
        if self.layout == Layout::Raster {
            draw_text(self, x, y, 1, rgb, text);
            return;
        }
        let (width, height) = self.layout.extent().size();
        if y >= height {
            return;
        }
        for (index, part) in text.chunks(TEXT_GLYPHS).enumerate() {
            let x = x.saturating_add(index * TEXT_GLYPHS * 6);
            if x >= width {
                break;
            }
            let mut bytes = [b' '; TEXT_GLYPHS];
            bytes[..part.len()].copy_from_slice(part);
            self.command(x, y, u32::from_le_bytes(bytes), TEXT_COMMAND | (rgb & RGB));
        }
    }

    fn command(&mut self, x: usize, y: usize, data: u32, color: u32) {
        if self.commands == MAX_COMMANDS {
            return;
        }
        let [origin, word, rgb] = &self.words[1 + self.commands * 3..][..3] else {
            unreachable!()
        };
        origin.store((y as u32) << 16 | x as u32, Ordering::Relaxed);
        word.store(data, Ordering::Relaxed);
        rgb.store(color, Ordering::Relaxed);
        self.commands += 1;
    }
}

impl Canvas for SurfaceCanvas<'_> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let (columns, rows) = self.layout.extent().size();
        let right = x.saturating_add(width).min(columns);
        let bottom = y.saturating_add(height).min(rows);
        if x >= right || y >= bottom {
            return;
        }
        match self.layout {
            Layout::Raster => {
                for row in y..bottom {
                    for column in x..right {
                        self.words[row * columns + column].store(rgb, Ordering::Relaxed);
                    }
                }
            }
            Layout::Commands(_) => {
                let size = ((bottom - y) as u32) << 16 | (right - x) as u32;
                self.command(x, y, size, rgb & RGB);
            }
        }
    }
}
