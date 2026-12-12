//! Window applications: the client side of the desktop surface protocol.
//!
//! The desktop server starts a window application, then grants it one
//! surface buffer with the header and the first events already written (ADR
//! 0086, ADR 0087). An application implements [`Application`] and hands it
//! to [`run`], which waits for the surface, paints the first frame and then
//! repaints after each batch of events that changes the picture. It can
//! prepare a frame privately while the server still owns the shared frame.
//! See ADR 0091 and the desktop back-buffer decision.

use crate::{display, heap::HeapAllocator};
use core::{
    alloc::{GlobalAlloc, Layout as Allocation},
    cell::OnceCell,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use nova_abi::{
    buffers, clipboard,
    surface::{self, CLIP_CHUNK_BYTES, ClipReply, ClipStatus, Layout, Surface},
    user::TASK_NOT_FOUND,
};

pub use nova_abi::{
    desktop::Rect,
    keyboard::NavigationKey,
    paint::Canvas,
    surface::{Event, Extent, RASTER_EXTENT, SurfaceCanvas, WindowOptions, WindowTitle},
};

/// Why a window application could not open its surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The task cannot obtain a read-write surface buffer.
    Buffer,
    /// The server speaks another protocol version or surface size.
    Protocol,
}

impl OpenError {
    /// The exit code `run` returns for this error.
    pub fn code(self) -> u64 {
        match self {
            Self::Buffer => 3,
            Self::Protocol => 4,
        }
    }
}

/// A window application's picture and its reaction to events.
pub trait Application {
    /// Suggest a title and logical drawable size for the first window frame.
    fn window_options(&self) -> WindowOptions {
        WindowOptions::default()
    }

    /// Apply one event. Return whether the picture changed.
    fn event(&mut self, event: Event) -> bool;
    /// Apply the initial or updated drawable extent.
    fn resize(&mut self, _extent: Extent) {}
    /// Draw the whole picture.
    fn paint(&self, canvas: &mut SurfaceCanvas<'_>);
    /// Do background work between batches of events, such as reading the
    /// output of a program the application runs. Return whether the
    /// picture changed.
    fn idle(&mut self) -> bool {
        false
    }
}

/// Wait for the server's grant of the surface and check it.
pub fn open() -> Result<(Surface<'static>, Layout), OpenError> {
    // The server grants the surface right after spawning its client.
    let (address, detail) = loop {
        match display::query_grant(0) {
            Ok(grant) => break grant,
            Err(TASK_NOT_FOUND) => display::yield_now(),
            Err(_) => return Err(OpenError::Buffer),
        }
    };
    if detail != buffers::detail(surface::PAGES as usize, true) {
        return Err(OpenError::Buffer);
    }
    // SAFETY: The grant maps the surface read-write until this task exits;
    // the server retires this task before destroying the surface.
    let surface = unsafe { surface_at(address) };
    MAILBOX.store(address, Ordering::Relaxed);
    surface
        .initial_layout()
        .map(|layout| (surface, layout))
        .ok_or(OpenError::Protocol)
}

/// View a mapped surface buffer.
///
/// # Safety
/// `address` must map a live read-write surface buffer for the lifetime
/// of the returned surface.
pub unsafe fn surface_at<'a>(address: u64) -> Surface<'a> {
    // SAFETY: The caller guarantees a live mapping of `surface::PAGES`
    // pages, which holds `surface::WORDS` aligned words.
    let words = unsafe {
        core::slice::from_raw_parts(
            core::ptr::with_exposed_provenance::<AtomicU32>(address as usize),
            surface::WORDS,
        )
    };
    Surface::new(words).expect("surface buffers hold every word")
}

/// Run an application until the server retires its task.
/// Return an [`OpenError`] code when the surface cannot be opened.
pub fn run(application: &mut impl Application) -> u64 {
    run_loop(application, None)
}

/// Opt in to a close notification and call `on_close` before exiting.
/// The server retains the ability to stop an unresponsive task.
pub fn run_with_close<A: Application>(application: &mut A, on_close: fn(&mut A)) -> u64 {
    run_loop(application, Some(on_close))
}

fn run_loop<A: Application>(application: &mut A, on_close: Option<fn(&mut A)>) -> u64 {
    let (surface, mut layout) = match open() {
        Ok(surface) => surface,
        Err(error) => return error.code(),
    };
    surface.set_window_options(application.window_options());
    application.resize(layout.extent());
    let on_close = on_close.filter(|_| surface.accept_close_notification());
    let buffer = OnceCell::new();
    let mut dirty = true;
    let mut pending = None;
    loop {
        // Take initial focus before the first frame, and keep draining the
        // event ring even while the server has a presentation in flight.
        dirty |= take_events(&surface, application, &mut layout);
        dirty |= application.idle();
        if let Some(on_close) = on_close
            && surface.close_requested()
        {
            on_close(application);
            return 0;
        }
        if dirty {
            pending = None;
            if surface.may_draw() {
                present(&surface, application, layout);
                dirty = false;
            } else if let Some(words) = *buffer.get_or_init(allocate_back_buffer) {
                let mut canvas = SurfaceCanvas::buffered(words, layout);
                application.paint(&mut canvas);
                pending = Some(canvas);
                dirty = false;
            }
        }
        if let Some(canvas) = &pending
            && surface.try_present_buffered(canvas).is_some()
        {
            pending = None;
        }
        display::yield_now();
    }
}

fn allocate_back_buffer() -> Option<&'static [AtomicU32; surface::PAYLOAD_WORDS]> {
    type Words = [AtomicU32; surface::PAYLOAD_WORDS];
    // SAFETY: HeapAllocator owns the task heap. The nonzero layout has the
    // array's alignment and zero is valid for every AtomicU32. On success the
    // buffer belongs to run's event loop until task exit reclaims the heap.
    // Allocation failure leaves the loop free to draw after acknowledgement.
    unsafe {
        HeapAllocator
            .alloc_zeroed(Allocation::new::<Words>())
            .cast::<Words>()
            .as_ref()
    }
}

fn take_events(
    surface: &Surface<'_>,
    application: &mut impl Application,
    layout: &mut Layout,
) -> bool {
    let mut changed = false;
    for _ in 0..surface::EVENTS {
        let Some(event) = surface.next_event() else {
            break;
        };
        match event {
            Some(Event::Resize(extent)) if matches!(layout, Layout::Commands(_)) => {
                *layout = Layout::Commands(extent);
                application.resize(extent);
                changed = true;
            }
            Some(Event::Resize(_)) | None => {}
            Some(event) => changed |= application.event(event),
        }
    }
    changed
}

fn present(surface: &Surface<'_>, application: &impl Application, layout: Layout) {
    let mut canvas = surface.canvas(layout);
    application.paint(&mut canvas);
    surface.present(canvas);
}

/// The address of this task's surface, for the clipboard; zero until
/// [`open`] maps it.
static MAILBOX: AtomicU64 = AtomicU64::new(0);
/// The last clipboard request's sequence number.
static CLIP_SEQUENCE: AtomicU32 = AtomicU32::new(0);
/// Yields to wait for the server's clipboard reply before giving up.
const CLIP_WAIT_YIELDS: usize = 100_000;

/// Why a clipboard operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    /// The window is not focused, or has no surface.
    Denied,
    /// The text is larger than the clipboard.
    TooLarge,
    /// The server did not answer, or the receiver refused a chunk.
    Failed,
}

fn mailbox() -> Result<Surface<'static>, ClipboardError> {
    match MAILBOX.load(Ordering::Relaxed) {
        0 => Err(ClipboardError::Denied),
        // SAFETY: `open` stored the address of the surface mapping, which
        // lives until this task exits.
        address => Ok(unsafe { surface_at(address) }),
    }
}

/// Send one request and wait for its reply.
fn exchange(surface: &Surface<'_>, send: impl Fn(u32)) -> Result<ClipReply, ClipboardError> {
    let sequence = CLIP_SEQUENCE.load(Ordering::Relaxed) % 0x0fff_ffff + 1;
    CLIP_SEQUENCE.store(sequence, Ordering::Relaxed);
    send(sequence);
    for _ in 0..CLIP_WAIT_YIELDS {
        if let Some(reply) = surface.clip_reply(sequence) {
            return match reply.status {
                ClipStatus::Done => Ok(reply),
                ClipStatus::Denied => Err(ClipboardError::Denied),
                ClipStatus::Full => Err(ClipboardError::TooLarge),
                ClipStatus::Invalid => Err(ClipboardError::Failed),
            };
        }
        display::yield_now();
    }
    Err(ClipboardError::Failed)
}

/// Replace the desktop clipboard with UTF-8 `text`. Only the focused
/// window may copy (docs/adr/gui-clipboard.md).
pub fn copy(text: &[u8]) -> Result<(), ClipboardError> {
    if text.len() > clipboard::CAPACITY {
        return Err(ClipboardError::TooLarge);
    }
    let surface = mailbox()?;
    let mut offset = 0;
    loop {
        let chunk = &text[offset..(offset + CLIP_CHUNK_BYTES).min(text.len())];
        let last = offset + chunk.len() == text.len();
        exchange(&surface, |sequence| {
            surface.clip_put(sequence, chunk, offset == 0, last);
        })?;
        if last {
            return Ok(());
        }
        offset += chunk.len();
    }
}

/// Read the desktop clipboard's UTF-8 text and give it to `take` in chunks,
/// which may split a character. `take` returns false to stop. Only the
/// focused window may paste.
pub fn paste(mut take: impl FnMut(&[u8]) -> bool) -> Result<(), ClipboardError> {
    let surface = mailbox()?;
    let mut offset = 0;
    let mut chunk = [0; CLIP_CHUNK_BYTES];
    loop {
        let reply = exchange(&surface, |sequence| surface.clip_get(sequence, offset))?;
        let chunk = &mut chunk[..reply.length];
        surface.clip_data(chunk);
        if !take(chunk) {
            return Err(ClipboardError::Failed);
        }
        if reply.last {
            return Ok(());
        }
        if reply.length == 0 {
            return Err(ClipboardError::Failed);
        }
        offset += reply.length;
    }
}
