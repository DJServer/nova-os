//! Notes: a two-line window editor. Hover previews a row. Clicking a row
//! moves the insertion caret. The caret and bottom bar show keyboard focus.

#![no_std]
#![no_main]

use nova_abi::{
    notes::{FOCUS_BAR, Notes, ROW_HEIGHT, TEXT_LEFT, View},
    paint::Canvas,
    surface::{Event, Extent, RASTER_EXTENT, SurfaceCanvas},
};
use nova_user::{
    process::{self, Args},
    window::{self, Application},
};

nova_user::entry!(main);

const BACKGROUND: u32 = 0x80_30_50;
const FOREGROUND: u32 = 0xff_e0_80;
const HOVER_BACKGROUND: u32 = 0xa0_42_65;
struct NotesWindow {
    notes: Notes,
    extent: Extent,
    focused: bool,
    hover: Option<(usize, usize)>,
    /// The last press outside the edit rows.
    mark: Option<(usize, usize)>,
}

impl NotesWindow {
    fn view(&self) -> View<'_> {
        let (width, height) = self.extent.size();
        View::new(&self.notes, width, height)
    }

    fn hovered_row(&self) -> Option<usize> {
        let (x, y) = self.hover?;
        self.view().hit(x, y).map(|(_, _, row)| row)
    }

    fn hover(&mut self, point: Option<(usize, usize)>) -> bool {
        let old = self.hovered_row();
        self.hover = point;
        self.hovered_row() != old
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
                self.hover = None;
                if let Some((line, column, _)) = self.view().hit(x, y) {
                    self.notes.place_caret(line, column);
                    self.mark = None;
                } else {
                    self.mark = Some((x, y));
                }
            }
            Event::Hover { x, y } => {
                return self.hover(Some((usize::from(x), usize::from(y))));
            }
            Event::Leave => return self.hover(None),
            Event::Move { .. } | Event::Release { .. } | Event::Resize(_) | Event::Wheel { .. } => {
                return false;
            }
        }
        true
    }

    fn resize(&mut self, extent: Extent) {
        self.extent = extent;
        self.hover = None;
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let (width, height) = self.extent.size();
        canvas.fill_rect(0, 0, width, height, BACKGROUND);
        canvas.text(4, 4, FOREGROUND, b"NOTES");
        let view = self.view();
        let hovered = self.hovered_row();
        for (row, text) in view.rows() {
            if hovered == Some(row) {
                canvas.fill_rect(
                    2,
                    row,
                    width.saturating_sub(4),
                    ROW_HEIGHT,
                    HOVER_BACKGROUND,
                );
            }
            canvas.text(TEXT_LEFT, row, FOREGROUND, text);
        }
        if self.focused {
            if let Some((x, row)) = view.caret() {
                canvas.fill_rect(x, row, 1, ROW_HEIGHT - 1, FOREGROUND);
            }
            canvas.fill_rect(
                0,
                height.saturating_sub(FOCUS_BAR),
                width,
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
        extent: RASTER_EXTENT,
        focused: false,
        hover: None,
        mark: None,
    })
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
