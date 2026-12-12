//! Notes: a two-line window editor. Hover previews a row. Clicking a row
//! moves the insertion caret, and a drag or Shift with a caret key selects;
//! Ctrl+A, Ctrl+C, Ctrl+X and Ctrl+V use the desktop clipboard
//! (docs/adr/gui-notes-selection.md). The caret and bottom bar show
//! keyboard focus.

#![no_std]
#![no_main]

use nova_abi::{
    keyboard::NavigationKey,
    notes::{COLUMNS, FOCUS_BAR, LINES, Notes, ROW_HEIGHT, TEXT_LEFT, View},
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
const SELECTION: u32 = 0xc0_70_90;
/// The most cells a note holds, with a line feed between its lines.
const NOTE_CELLS: usize = LINES * (COLUMNS + 1);

/// Control bytes of Ctrl with a letter.
const fn ctrl(letter: u8) -> u8 {
    letter & 0x1f
}

struct NotesWindow {
    notes: Notes,
    extent: Extent,
    focused: bool,
    hover: Option<(usize, usize)>,
    /// The last press outside the edit rows.
    mark: Option<(usize, usize)>,
    /// A press on a row selects while the pointer moves.
    dragging: bool,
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

    /// Copy the selection to the clipboard as UTF-8, and remove it for a
    /// cut.
    fn copy(&mut self, cut: bool) -> bool {
        let mut cells = [0; NOTE_CELLS];
        let count = self.notes.selected(&mut cells);
        if count == 0 {
            return false;
        }
        let mut text = [0; 2 * NOTE_CELLS];
        let length = nova_abi::text::encode_all(&cells[..count], &mut text);
        window::copy(&text[..length]).is_ok() && cut && self.notes.delete_selection()
    }

    /// Paste the clipboard's start, as much as a note can hold.
    fn paste(&mut self) -> bool {
        let mut text = [0; 4 * NOTE_CELLS];
        let mut length = 0;
        let pasted = window::paste(|chunk| {
            let take = chunk.len().min(text.len() - length);
            text[length..length + take].copy_from_slice(&chunk[..take]);
            length += take;
            length < text.len()
        });
        if pasted.is_err() {
            return false;
        }
        let mut cells = [0; 4 * NOTE_CELLS];
        let mut count = 0;
        nova_abi::text::decode_all(&text[..length], |cell| {
            if count < cells.len() {
                cells[count] = cell;
                count += 1;
            }
        });
        self.notes.paste(&cells[..count])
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
            Event::Key(byte) if byte == ctrl(b'a') => return self.notes.select_all(),
            Event::Key(byte) if byte == ctrl(b'c') => return self.copy(false),
            Event::Key(byte) if byte == ctrl(b'x') => return self.copy(true),
            Event::Key(byte) if byte == ctrl(b'v') => return self.paste(),
            Event::Navigation(NavigationKey::Copy) => return self.copy(false),
            Event::Navigation(NavigationKey::Cut) => return self.copy(true),
            Event::Navigation(NavigationKey::Paste) => return self.paste(),
            Event::Key(byte) => return self.notes.key(byte),
            Event::Navigation(key) => return self.notes.navigation_key(key),
            Event::Focus(focused) => self.focused = focused,
            Event::Press { x, y } => {
                let (x, y) = (usize::from(x), usize::from(y));
                self.hover = None;
                if let Some((line, column, _)) = self.view().hit(x, y) {
                    self.notes.click(line, column);
                    self.mark = None;
                    self.dragging = true;
                } else {
                    self.mark = Some((x, y));
                }
            }
            Event::Hover { x, y } => {
                return self.hover(Some((usize::from(x), usize::from(y))));
            }
            Event::Leave => return self.hover(None),
            Event::Move { x, y } if self.dragging => {
                let hit = self.view().hit(usize::from(x), usize::from(y));
                return hit.is_some_and(|(line, column, _)| self.notes.select_to(line, column));
            }
            Event::Release { .. } => {
                self.dragging = false;
                return false;
            }
            Event::Move { .. } | Event::Resize(_) | Event::Wheel { .. } => return false,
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
        for (visual, (row, text)) in view.rows().enumerate() {
            if hovered == Some(row) {
                canvas.fill_rect(
                    2,
                    row,
                    width.saturating_sub(4),
                    ROW_HEIGHT,
                    HOVER_BACKGROUND,
                );
            }
            if let Some((x, span)) = view.selection_span(visual) {
                canvas.fill_rect(x, row, span, ROW_HEIGHT, SELECTION);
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
        dragging: false,
    })
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
