//! The text model of the notes window application: two lines of printable
//! characters edited with the keys the desktop routes to its client. A
//! selection runs from an anchor to the caret; typing, Backspace, Delete and
//! a paste replace it (docs/adr/gui-notes-selection.md).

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
    /// The other end of the selection, when one is being made.
    anchor: Option<(usize, usize)>,
}

impl Notes {
    pub const fn new() -> Self {
        Self {
            text: [[0; COLUMNS]; LINES],
            lengths: [0; LINES],
            line: 0,
            column: 0,
            anchor: None,
        }
    }

    /// The selection's ordered ends as lines and columns, when it holds
    /// something.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let caret = self.caret();
        (anchor != caret).then(|| (anchor.min(caret), anchor.max(caret)))
    }

    /// Copy the selected cells into `out`, the lines joined by a line feed,
    /// and return how many it took.
    pub fn selected(&self, out: &mut [u8]) -> usize {
        let Some((start, end)) = self.selection() else {
            return 0;
        };
        let mut count = 0;
        for line in start.0..=end.0 {
            if line != start.0 && count < out.len() {
                out[count] = ENTER;
                count += 1;
            }
            let from = if line == start.0 { start.1 } else { 0 };
            let to = if line == end.0 {
                end.1
            } else {
                self.lengths[line]
            };
            let piece = &self.line(line)[from..to];
            let take = piece.len().min(out.len() - count);
            out[count..count + take].copy_from_slice(&piece[..take]);
            count += take;
        }
        count
    }

    /// Place the caret and drop the selection: a click.
    pub fn click(&mut self, line: usize, column: usize) -> bool {
        let had = self.selection().is_some();
        self.anchor = None;
        self.place_caret(line, column) || had
    }

    /// Move the caret as `click` does, selecting from where it was: a drag.
    pub fn select_to(&mut self, line: usize, column: usize) -> bool {
        let anchor = *self.anchor.get_or_insert(self.caret());
        let moved = self.place_caret(line, column);
        self.anchor = Some(anchor);
        moved
    }

    /// Select both lines.
    pub fn select_all(&mut self) -> bool {
        let before = self.selection();
        self.anchor = Some((0, 0));
        self.line = LINES - 1;
        self.column = self.lengths[LINES - 1];
        self.selection() != before
    }

    /// Remove the selected cells; lines stay apart. Return whether there
    /// were any.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.anchor = None;
        if start.0 == end.0 {
            let line = start.0;
            self.text[line].copy_within(end.1..self.lengths[line], start.1);
            self.lengths[line] -= end.1 - start.1;
        } else {
            self.lengths[start.0] = start.1;
            let last = end.0;
            self.text[last].copy_within(end.1..self.lengths[last], 0);
            self.lengths[last] -= end.1;
            self.lengths[start.0 + 1..end.0].fill(0);
        }
        self.line = start.0;
        self.column = start.1;
        true
    }

    /// Insert character cells at the caret in place of the selection. A
    /// line feed continues at the start of the next line; cells beyond a
    /// line's room or past the last line are dropped. Return whether the
    /// note changed.
    pub fn paste(&mut self, cells: &[u8]) -> bool {
        let mut changed = self.delete_selection();
        for &cell in cells {
            match cell {
                ENTER if self.line + 1 < LINES => {
                    self.line += 1;
                    self.column = 0;
                }
                ENTER => break,
                cell if crate::text::is_printable(cell) && self.lengths[self.line] < COLUMNS => {
                    self.insert(cell);
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    fn insert(&mut self, byte: u8) {
        let (line, column) = (self.line, self.column);
        let length = self.lengths[line];
        self.text[line].copy_within(column..length, column + 1);
        self.text[line][column] = byte;
        self.lengths[line] += 1;
        self.column += 1;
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
        let printable = crate::text::is_printable(byte);
        if (printable || matches!(byte, BACKSPACE | DELETE)) && self.delete_selection() {
            if printable {
                self.insert(byte);
            }
            return true;
        }
        self.anchor = None;
        let line = self.line;
        let length = self.lengths[line];
        let column = self.column;
        match byte {
            byte if printable && length < COLUMNS => self.insert(byte),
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
    /// Shift with a move selects; a plain move drops the selection.
    pub fn navigation_key(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;

        if key.selects() {
            let anchor = *self.anchor.get_or_insert(self.caret());
            let moved = self.move_caret(key.plain());
            self.anchor = Some(anchor);
            return moved;
        }
        if key == Delete && self.delete_selection() {
            return true;
        }
        let had = self
            .anchor
            .take()
            .is_some_and(|anchor| anchor != self.caret());
        self.move_caret(key) || had
    }

    fn move_caret(&mut self, key: NavigationKey) -> bool {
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
            _ => return false,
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

    /// The selected part of visual row `visual`, from `rows`, as a pixel
    /// X and width.
    pub fn selection_span(&self, visual: usize) -> Option<(usize, usize)> {
        let (start, end) = self.note.selection()?;
        let (line, first, text) = self.fragment(visual)?;
        let from = if line == start.0 { start.1 } else { 0 };
        let to = if line == end.0 { end.1 } else { usize::MAX };
        if line < start.0 || line > end.0 {
            return None;
        }
        let from = from.max(first);
        let to = to.min(first + text.len());
        (from < to).then(|| {
            (
                TEXT_LEFT + (from - first) * CELL_WIDTH,
                (to - from) * CELL_WIDTH,
            )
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
