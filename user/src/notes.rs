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
const HOVER_BACKGROUND: u32 = 0xa0_42_65;
const LINE_HEIGHT: usize = 8;
/// Rows of the bar drawn along the bottom edge while the window has focus.
const FOCUS_BAR: usize = 2;
/// The top row of each line of text: below the label, 10 rows apart.
const LINE_ROWS: [usize; nova_abi::notes::LINES] = [16, 26];

struct NotesWindow {
    notes: Notes,
    focused: bool,
    hovered_line: Option<usize>,
    /// The surface pixel of the last press.
    mark: Option<(usize, usize)>,
}

impl NotesWindow {
    fn hover_line(&mut self, line: Option<usize>) -> bool {
        let changed = self.hovered_line != line;
        self.hovered_line = line;
        changed
    }
}

impl Application for NotesWindow {
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Key(byte) => return self.notes.key(byte),
            Event::Focus(focused) => self.focused = focused,
            Event::Press { x, y } => {
                self.hovered_line = None;
                self.mark = Some((usize::from(x), usize::from(y)));
            }
            Event::Hover { x, y } => {
                let (x, y) = (usize::from(x), usize::from(y));
                let line = LINE_ROWS.iter().position(|&row| {
                    (2..surface::WIDTH - 2).contains(&x) && (row..row + LINE_HEIGHT).contains(&y)
                });
                return self.hover_line(line);
            }
            Event::Leave => return self.hover_line(None),
            Event::Move { .. } | Event::Release { .. } => return false,
        }
        true
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        canvas.fill_rect(0, 0, surface::WIDTH, surface::HEIGHT, BACKGROUND);
        draw_text(canvas, 4, 4, 1, FOREGROUND, b"NOTES");
        for (index, &row) in LINE_ROWS.iter().enumerate() {
            if self.hovered_line == Some(index) {
                canvas.fill_rect(2, row, surface::WIDTH - 4, LINE_HEIGHT, HOVER_BACKGROUND);
            }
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
        hovered_line: None,
        mark: None,
    })
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
