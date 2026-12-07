//! Notes: a window application for the desktop server. It keeps two lines
//! of text typed into its window, marks its last press and draws a bar along
//! its bottom edge while its window has focus. See ADR 0091.

#![no_std]
#![no_main]

use nova_abi::{
    notes::Notes,
    paint::{Canvas, draw_text},
    surface::{self, Event, SurfaceCanvas},
};
use nova_user::{
    process::{self, Args},
    window::{self, Application},
};

nova_user::entry!(main);

const BACKGROUND: u32 = 0x80_30_50;
const FOREGROUND: u32 = 0xff_e0_80;
/// Rows of the bar drawn along the bottom edge while the window has focus.
const FOCUS_BAR: usize = 2;
/// The top row of each line of text: below the label, 10 rows apart.
const LINE_ROWS: [usize; nova_abi::notes::LINES] = [16, 26];

struct NotesWindow {
    notes: Notes,
    focused: bool,
    /// The surface pixel of the last press.
    mark: Option<(usize, usize)>,
}

impl Application for NotesWindow {
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Key(byte) => return self.notes.key(byte),
            Event::Focus(focused) => self.focused = focused,
            Event::Press { x, y } => self.mark = Some((usize::from(x), usize::from(y))),
            Event::Move { .. } | Event::Release { .. } => return false,
        }
        true
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        canvas.fill_rect(0, 0, surface::WIDTH, surface::HEIGHT, BACKGROUND);
        draw_text(canvas, 4, 4, 1, FOREGROUND, b"NOTES");
        for (index, &row) in LINE_ROWS.iter().enumerate() {
            draw_text(canvas, 4, row, 1, FOREGROUND, self.notes.line(index));
        }
        if self.focused {
            canvas.fill_rect(
                0,
                surface::HEIGHT - FOCUS_BAR,
                surface::WIDTH,
                FOCUS_BAR,
                FOREGROUND,
            );
        }
        if let Some((x, y)) = self.mark {
            // A 3 by 3 square centered on the press, clipped by the canvas.
            canvas.fill_rect(x.saturating_sub(1), y.saturating_sub(1), 3, 3, FOREGROUND);
        }
    }
}

fn main(_: Args<'_>) -> u64 {
    window::run(&mut NotesWindow {
        notes: Notes::new(),
        focused: false,
        mark: None,
    })
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
