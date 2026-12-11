//! The text model of the notes window application: two lines of printable
//! characters edited with the keys the desktop routes to its client.

use crate::keyboard::NavigationKey;

/// Lines a note holds.
pub const LINES: usize = 2;
/// Characters per stored line, independent of its viewport.
pub const COLUMNS: usize = 15;

const ENTER: u8 = b'\n';
const RETURN: u8 = b'\r';
const BACKSPACE: u8 = 8;
const DELETE: u8 = 0x7f;

/// A fixed-size note and its insertion position.
/// Notes compare by their visible lines and caret.
#[derive(Clone, Debug, Default)]
pub struct Notes {
    text: [[u8; COLUMNS]; LINES],
    lengths: [usize; LINES],
    line: usize,
    column: usize,
}

impl Notes {
    pub const fn new() -> Self {
        Self {
            text: [[0; COLUMNS]; LINES],
            lengths: [0; LINES],
            line: 0,
            column: 0,
        }
    }

    /// Set the insertion position on an existing line, capped at its end.
    /// Return whether the caret moved.
    pub fn place_caret(&mut self, line: usize, column: usize) -> bool {
        let Some(length) = self.lengths.get(line) else {
            return false;
        };
        let column = column.min(*length);
        let changed = self.caret() != (line, column);
        self.line = line;
        self.column = column;
        changed
    }

    /// Apply a key to the current insertion position.
    ///
    /// Printable bytes insert while the line has room. Enter moves to the
    /// end of the next line. Backspace deletes to the left of the caret or
    /// moves back to the previous line from an empty one.
    pub fn key(&mut self, byte: u8) -> bool {
        let line = self.line;
        let length = self.lengths[line];
        let column = self.column;
        match byte {
            byte if crate::text::is_printable(byte) && length < COLUMNS => {
                self.text[line].copy_within(column..length, column + 1);
                self.text[line][column] = byte;
                self.lengths[line] += 1;
                self.column += 1;
            }
            ENTER | RETURN if line + 1 < LINES => {
                return self.place_caret(line + 1, self.lengths[line + 1]);
            }
            BACKSPACE | DELETE if column != 0 => {
                self.remove_at(column - 1);
                self.column -= 1;
            }
            BACKSPACE | DELETE if length == 0 && line != 0 => {
                return self.place_caret(line - 1, self.lengths[line - 1]);
            }
            _ => return false,
        }
        true
    }

    /// Move the caret with the keyboard, or delete the character to its right.
    pub fn navigation_key(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;

        let (line, column) = self.caret();
        let length = self.lengths[line];
        let (line, column) = match key {
            Left if column == 0 && line != 0 => (line - 1, self.lengths[line - 1]),
            Left => (line, column.saturating_sub(1)),
            Right if column == length && line + 1 < LINES => (line + 1, 0),
            Right => (line, column + 1),
            Up => (line.saturating_sub(1), column),
            Down => ((line + 1).min(LINES - 1), column),
            PageUp => (line.saturating_sub(8), column),
            PageDown => ((line + 8).min(LINES - 1), column),
            Home => (line, 0),
            End => (line, length),
            Delete if column < length => {
                self.remove_at(column);
                return true;
            }
            Delete | Menu | NextWindow | PreviousWindow | CloseWindow | WindowMenu
            | LayoutLatin | LayoutCyrillic => return false,
        };
        self.place_caret(line, column)
    }

    fn remove_at(&mut self, column: usize) {
        let line = self.line;
        self.text[line].copy_within(column + 1..self.lengths[line], column);
        self.lengths[line] -= 1;
    }

    /// The characters of line `index`.
    pub fn line(&self, index: usize) -> &[u8] {
        &self.text[index][..self.lengths[index]]
    }

    /// The line the cursor is on.
    pub fn current(&self) -> usize {
        self.line
    }

    /// The line and insertion column.
    pub fn caret(&self) -> (usize, usize) {
        (self.line, self.column)
    }
}

impl PartialEq for Notes {
    fn eq(&self, other: &Self) -> bool {
        self.caret() == other.caret()
            && (0..LINES).all(|index| self.line(index) == other.line(index))
    }
}

impl Eq for Notes {}

pub const TEXT_LEFT: usize = 4;
pub const CELL_WIDTH: usize = 6;
pub const ROW_HEIGHT: usize = 8;
pub const FOCUS_BAR: usize = 2;
const FIRST_ROW: usize = 16;
const ROW_PITCH: usize = 10;

/// A note's wrapped rows and caret for one viewport. Reflow leaves the
/// stored lines and insertion offset intact.
pub struct View<'a> {
    note: &'a Notes,
    width: usize,
    columns: usize,
    top: usize,
    count: usize,
}

impl<'a> View<'a> {
    pub fn new(note: &'a Notes, width: usize, height: usize) -> Self {
        let columns = (width.saturating_sub(TEXT_LEFT + 2) / CELL_WIDTH).max(1);
        let capacity = height
            .checked_sub(FIRST_ROW + ROW_HEIGHT + FOCUS_BAR)
            .map_or(0, |space| 1 + space / ROW_PITCH);
        let mut view = Self {
            note,
            width,
            columns,
            top: 0,
            count: 0,
        };
        let total = (0..LINES).map(|line| view.row_count(line)).sum::<usize>();
        let (caret, _) = view.caret_row();
        view.top = if capacity == 0 {
            total
        } else {
            (caret + 1).saturating_sub(capacity)
        };
        view.count = (total - view.top).min(capacity);
        view
    }

    fn row_count(&self, line: usize) -> usize {
        self.note.line(line).len().div_ceil(self.columns).max(1)
    }

    fn caret_row(&self) -> (usize, usize) {
        let (line, column) = self.note.caret();
        let row = (column / self.columns).min(self.row_count(line) - 1);
        let previous = (0..line).map(|index| self.row_count(index)).sum::<usize>();
        (previous + row, column - row * self.columns)
    }

    fn fragment(&self, visual: usize) -> Option<(usize, usize, &'a [u8])> {
        let mut row = self.top + visual;
        for line in 0..LINES {
            let rows = self.row_count(line);
            if row < rows {
                let text = self.note.line(line);
                let start = row * self.columns;
                return Some((
                    line,
                    start,
                    &text[start..(start + self.columns).min(text.len())],
                ));
            }
            row -= rows;
        }
        None
    }

    pub fn rows(&self) -> impl Iterator<Item = (usize, &'a [u8])> + '_ {
        (0..self.count).filter_map(|row| {
            self.fragment(row)
                .map(|(_, _, text)| (FIRST_ROW + row * ROW_PITCH, text))
        })
    }

    pub fn hit(&self, x: usize, y: usize) -> Option<(usize, usize, usize)> {
        if !(2..self.width.saturating_sub(2)).contains(&x) {
            return None;
        }
        let y = y.checked_sub(FIRST_ROW)?;
        let row = y / ROW_PITCH;
        if row >= self.count || y % ROW_PITCH >= ROW_HEIGHT {
            return None;
        }
        let (line, start, text) = self.fragment(row)?;
        let column = (x.saturating_sub(TEXT_LEFT) + CELL_WIDTH / 2) / CELL_WIDTH;
        Some((
            line,
            start + column.min(text.len()),
            FIRST_ROW + row * ROW_PITCH,
        ))
    }

    pub fn caret(&self) -> Option<(usize, usize)> {
        let (row, column) = self.caret_row();
        let visible = row.checked_sub(self.top)?;
        (visible < self.count).then_some((
            TEXT_LEFT - 1 + column * CELL_WIDTH,
            FIRST_ROW + visible * ROW_PITCH,
        ))
    }
}
