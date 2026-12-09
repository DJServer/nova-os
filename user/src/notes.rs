//! Notes: a two-line window editor. Hover previews a row. Clicking a row
//! moves the insertion caret. The caret and bottom bar show keyboard focus.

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
const TEXT_LEFT: usize = 4;
const CELL_WIDTH: usize = 6;
/// Rows of the bar drawn along the bottom edge while the window has focus.
const FOCUS_BAR: usize = 2;
/// The top row of each line of text: below the label, 10 rows apart.
const LINE_ROWS: [usize; nova_abi::notes::LINES] = [16, 26];

fn row_at(x: usize, y: usize) -> Option<usize> {
    LINE_ROWS.iter().position(|&row| {
        (2..surface::WIDTH - 2).contains(&x) && (row..row + LINE_HEIGHT).contains(&y)
    })
}

struct NotesWindow {
    notes: Notes,
    focused: bool,
    hovered_line: Option<usize>,
    /// The last press outside the edit rows.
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
            Event::Navigation(key) => return self.notes.navigation_key(key),
            Event::Focus(focused) => self.focused = focused,
            Event::Press { x, y } => {
                let (x, y) = (usize::from(x), usize::from(y));
                self.hovered_line = None;
                if let Some(line) = row_at(x, y) {
                    let column = (x.saturating_sub(TEXT_LEFT) + CELL_WIDTH / 2) / CELL_WIDTH;
                    self.notes.place_caret(line, column);
                    self.mark = None;
                } else {
                    self.mark = Some((x, y));
                }
            }
            Event::Hover { x, y } => {
                return self.hover_line(row_at(usize::from(x), usize::from(y)));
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
            draw_text(
                canvas,
                TEXT_LEFT,
                row,
                1,
                FOREGROUND,
                self.notes.line(index),
            );
        }
        if self.focused {
            let (line, column) = self.notes.caret();
            let x = TEXT_LEFT - 1 + column * CELL_WIDTH;
            canvas.fill_rect(x, LINE_ROWS[line], 1, LINE_HEIGHT - 1, FOREGROUND);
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
