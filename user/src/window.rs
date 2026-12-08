//! Window applications: the client side of the desktop surface protocol.
//!
//! The desktop server starts a window application, then grants it one
//! surface buffer with the header and the first events already written (ADR
//! 0086, ADR 0087). An application implements [`Application`] and hands it
//! to [`run`], which waits for the surface, paints the first frame and then
//! repaints and presents after every batch of events that changes the
//! picture. See ADR 0091.

use crate::display;
use core::sync::atomic::AtomicU32;
use nova_abi::{
    buffers,
    surface::{self, Event, Surface, SurfaceCanvas},
    user::TASK_NOT_FOUND,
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
    /// Apply one event. Return whether the picture changed.
    fn event(&mut self, event: Event) -> bool;
    /// Draw the whole picture.
    fn paint(&self, canvas: &mut SurfaceCanvas<'_>);
}

/// Wait for the server's grant of the surface and check it.
pub fn open() -> Result<Surface<'static>, OpenError> {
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
    // the server revokes it only by exiting, which cancels this task.
    let surface = unsafe { surface_at(address) };
    if surface.compatible() {
        Ok(surface)
    } else {
        Err(OpenError::Protocol)
    }
}

/// View a mapped surface buffer.
///
/// # Safety
/// `address` must map a live read-write surface buffer for the rest of the
/// task's life.
pub unsafe fn surface_at(address: u64) -> Surface<'static> {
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

/// Open the surface and run `application` until the server exits, which
/// cancels this task. Return an [`OpenError`] code when the surface cannot be
/// opened.
pub fn run(application: &mut impl Application) -> u64 {
    let surface = match open() {
        Ok(surface) => surface,
        Err(error) => return error.code(),
    };
    // Take the events queued before the grant, so the first frame shows the
    // initial focus.
    take_events(&surface, application);
    present(&surface, application);
    loop {
        if surface.may_draw() && take_events(&surface, application) {
            present(&surface, application);
        } else {
            display::yield_now();
        }
    }
}

/// Apply every pending event the protocol knows. Return whether the picture
/// changed.
fn take_events(surface: &Surface<'_>, application: &mut impl Application) -> bool {
    let mut changed = false;
    while let Some(event) = surface.next_event() {
        if let Some(event) = event {
            changed |= application.event(event);
        }
    }
    changed
}

fn present(surface: &Surface<'_>, application: &impl Application) {
    application.paint(&mut surface.canvas());
    surface.present();
}
