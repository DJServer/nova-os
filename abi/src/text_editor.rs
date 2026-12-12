//! A multi-line plain-text editor over a caller-owned buffer, used by the
//! Desktop Files editor. Text is printable ASCII and line feeds. The model
//! keeps the caret visible in a viewport of rows and columns by scrolling
//! vertically and horizontally; it does not wrap lines. A selection runs
//! from an anchor to the caret; typing replaces it (docs/adr/gui-clipboard.md).

use crate::keyboard::NavigationKey;

const NEWLINE: u8 = b'\n';
const RETURN: u8 = b'\r';
const TAB: u8 = b'\t';
const BACKSPACE: u8 = 8;
const DELETE: u8 = 0x7f;
/// Spaces a tab becomes when a file is loaded or the key is typed.
const TAB_WIDTH: usize = 4;

/// Why loaded text was not taken unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LoadReport {
    /// The text did not fit and was cut at the buffer's capacity.
    pub truncated: bool,
    /// Carriage returns, tabs or bytes outside printable ASCII were changed.
    pub converted: bool,
}

pub struct TextEditor<'a> {
    buffer: &'a mut [u8],
    length: usize,
    /// Byte offset of the insertion point.
    caret: usize,
    /// The other end of the selection, when one is being made.
    anchor: Option<usize>,
    /// Column that vertical moves try to keep.
    goal: Option<usize>,
    /// First visible line and column.
    top: usize,
    left: usize,
    rows: usize,
    columns: usize,
    modified: bool,
}

impl<'a> TextEditor<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self {
            buffer,
            length: 0,
            caret: 0,
            anchor: None,
            goal: None,
            top: 0,
            left: 0,
            rows: 1,
            columns: 1,
            modified: false,
        }
    }

    /// Replace the text with UTF-8 `bytes`, normalized to character cells
    /// (`crate::text`) and line feeds. CR LF and lone CR become LF, a tab
    /// becomes spaces and any other character becomes `?`. Text beyond the
    /// capacity is dropped.
    pub fn load(&mut self, bytes: &[u8]) -> LoadReport {
        let mut report = LoadReport::default();
        let buffer = &mut *self.buffer;
        let mut length = 0;
        normalize(bytes, &mut report, |piece| {
            if length + piece.len() > buffer.len() {
                return false;
            }
            buffer[length..length + piece.len()].copy_from_slice(piece);
            length += piece.len();
            true
        });
        self.length = length;
        self.caret = 0;
        self.anchor = None;
        self.goal = None;
        self.top = 0;
        self.left = 0;
        self.modified = false;
        report
    }

    /// Paste UTF-8 `bytes` at the caret in place of the selection,
    /// normalized as `load` does. Text beyond the capacity is dropped.
    pub fn paste(&mut self, bytes: &[u8]) -> LoadReport {
        self.delete_selection();
        let mut report = LoadReport::default();
        let room = self.buffer.len() - self.length;
        let mut count = 0;
        normalize(bytes, &mut report, |piece| {
            if count + piece.len() > room {
                return false;
            }
            count += piece.len();
            true
        });
        if count != 0 {
            let at = self.caret;
            self.buffer.copy_within(at..self.length, at + count);
            let mut written = at;
            let buffer = &mut *self.buffer;
            normalize(bytes, &mut LoadReport::default(), |piece| {
                if written + piece.len() > at + count {
                    return false;
                }
                buffer[written..written + piece.len()].copy_from_slice(piece);
                written += piece.len();
                true
            });
            self.length += count;
            self.caret += count;
            self.modified = true;
        }
        self.goal = None;
        self.reveal();
        report
    }

    /// The selection's start and end offsets, when it holds something.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        (anchor != self.caret).then(|| (anchor.min(self.caret), anchor.max(self.caret)))
    }

    /// The selected cells and line feeds.
    pub fn selected(&self) -> &[u8] {
        self.selection()
            .map_or(&[], |(start, end)| &self.buffer[start..end])
    }

    /// Select the whole text.
    pub fn select_all(&mut self) -> bool {
        let before = self.selection();
        self.anchor = Some(0);
        self.caret = self.length;
        self.goal = None;
        self.reveal();
        self.selection() != before
    }

    /// Remove the selected text. Return whether there was any.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.buffer.copy_within(end..self.length, start);
        self.length -= end - start;
        self.caret = start;
        self.anchor = None;
        self.goal = None;
        self.modified = true;
        self.reveal();
        true
    }

    /// The selected columns of a viewport row, from its first visible
    /// column, end exclusive. A selected line break counts as one column
    /// after the line's text.
    pub fn selection_in_view(&self, row: usize) -> Option<(usize, usize)> {
        let (start, end) = self.selection()?;
        let line = self.top + row;
        if line >= self.lines() {
            return None;
        }
        let first = self.offset(line, 0);
        let last = self.line_end(first);
        let with_break = if last < self.length { last + 1 } else { last };
        let from = start.max(first);
        let to = end.min(with_break);
        if from >= to {
            return None;
        }
        let from = (from - first).saturating_sub(self.left);
        let to = (to - first).saturating_sub(self.left).min(self.columns);
        (from < to).then_some((from, to))
    }

    /// The text as character cells and line feeds; see `crate::text` for
    /// its UTF-8 form.
    pub fn text(&self) -> &[u8] {
        &self.buffer[..self.length]
    }

    pub fn capacity(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// Record that the current text was saved.
    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    /// Number of lines, at least one.
    pub fn lines(&self) -> usize {
        self.text().iter().filter(|&&byte| byte == NEWLINE).count() + 1
    }

    /// Line and column of the caret, from zero.
    pub fn caret(&self) -> (usize, usize) {
        let before = &self.buffer[..self.caret];
        let line = before.iter().filter(|&&byte| byte == NEWLINE).count();
        (line, self.caret - self.line_start(self.caret))
    }

    /// The caret relative to the viewport, when it is visible.
    pub fn caret_in_view(&self) -> Option<(usize, usize)> {
        let (line, column) = self.caret();
        let row = line.checked_sub(self.top)?;
        let column = column.checked_sub(self.left)?;
        (row < self.rows && column <= self.columns).then_some((row, column))
    }

    /// First visible line and column.
    pub fn scroll(&self) -> (usize, usize) {
        (self.top, self.left)
    }

    /// Set the viewport and scroll to keep the caret in it.
    pub fn set_viewport(&mut self, rows: usize, columns: usize) {
        self.rows = rows.max(1);
        self.columns = columns.max(1);
        self.reveal();
    }

    /// The visible part of each line in the viewport, from the top row.
    pub fn visible_rows(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.text()
            .split(|&byte| byte == NEWLINE)
            .skip(self.top)
            .take(self.rows)
            .map(|line| {
                let start = self.left.min(line.len());
                let end = (self.left + self.columns).min(line.len());
                &line[start..end]
            })
    }

    /// Apply a typed byte. Return whether the text or caret changed.
    pub fn key(&mut self, byte: u8) -> bool {
        match byte {
            BACKSPACE | DELETE if self.delete_selection() => true,
            byte if crate::text::is_printable(byte) => self.replace_selection(&[byte]),
            NEWLINE | RETURN => self.replace_selection(b"\n"),
            TAB => {
                self.delete_selection();
                let column = self.caret().1;
                let spaces = TAB_WIDTH - column % TAB_WIDTH;
                self.insert(&b"    "[..spaces])
            }
            BACKSPACE | DELETE if self.caret != 0 => {
                self.caret -= 1;
                self.remove(self.caret);
                true
            }
            _ => false,
        }
    }

    /// Move the caret, or delete the byte after it. A selecting key moves
    /// the caret and keeps the selection's anchor; a plain move ends the
    /// selection, and Left or Right then goes to its start or end.
    pub fn navigation_key(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;
        if key.selects() {
            let anchor = *self.anchor.get_or_insert(self.caret);
            let moved = self.navigation_key_keeping(key.plain());
            self.anchor = Some(anchor);
            return moved;
        }
        if let Some((start, end)) = self.selection() {
            match key {
                Left | Right => {
                    self.caret = if key == Left { start } else { end };
                    self.anchor = None;
                    self.goal = None;
                    self.reveal();
                    return true;
                }
                Delete => return self.delete_selection(),
                Up | Down | Home | End => {
                    self.anchor = None;
                    self.navigation_key_keeping(key);
                    return true;
                }
                _ => {}
            }
        }
        self.anchor = None;
        self.navigation_key_keeping(key)
    }

    fn navigation_key_keeping(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;
        let before = self.caret;
        match key {
            Left => {
                self.caret = self.caret.saturating_sub(1);
                self.goal = None;
            }
            Right => {
                self.caret = (self.caret + 1).min(self.length);
                self.goal = None;
            }
            Up | Down => return self.move_lines(key == Down, 1),
            Home => {
                self.caret = self.line_start(self.caret);
                self.goal = None;
            }
            End => {
                self.caret = self.line_end(self.caret);
                self.goal = None;
            }
            Delete if self.caret < self.length => {
                self.remove(self.caret);
                return true;
            }
            _ => return false,
        }
        self.reveal();
        self.caret != before
    }

    /// Move a viewport's height up or down.
    pub fn page(&mut self, down: bool) -> bool {
        self.anchor = None;
        let rows = self.rows.saturating_sub(1).max(1);
        let before = self.top;
        if down {
            self.top = (self.top + rows).min(self.lines().saturating_sub(1));
        } else {
            self.top = self.top.saturating_sub(rows);
        }
        let moved = self.move_lines(down, rows);
        moved || self.top != before
    }

    /// Place the caret at a viewport row and column, capped at the line end
    /// and the last line.
    pub fn place(&mut self, row: usize, column: usize) -> bool {
        self.anchor = None;
        self.place_keeping(row, column)
    }

    /// Move the caret to a viewport cell as `place` does, selecting from
    /// where it was: a pointer drag.
    pub fn select_to(&mut self, row: usize, column: usize) -> bool {
        let anchor = *self.anchor.get_or_insert(self.caret);
        let moved = self.place_keeping(row, column);
        self.anchor = Some(anchor);
        moved
    }

    fn place_keeping(&mut self, row: usize, column: usize) -> bool {
        let line = (self.top + row).min(self.lines() - 1);
        let before = self.caret;
        self.caret = self.offset(line, self.left + column);
        self.goal = None;
        self.reveal();
        self.caret != before
    }

    fn move_lines(&mut self, down: bool, count: usize) -> bool {
        let (line, column) = self.caret();
        let goal = *self.goal.get_or_insert(column);
        let target = if down {
            (line + count).min(self.lines() - 1)
        } else {
            line.saturating_sub(count)
        };
        let before = self.caret;
        if target == line {
            // Moving past the first or last line goes to its edge.
            self.caret = if down {
                self.line_end(self.caret)
            } else {
                self.line_start(self.caret)
            };
            self.goal = None;
        } else {
            self.caret = self.offset(target, goal);
        }
        self.reveal();
        self.caret != before
    }

    fn replace_selection(&mut self, bytes: &[u8]) -> bool {
        let removed = self.delete_selection();
        self.insert(bytes) || removed
    }

    fn insert(&mut self, bytes: &[u8]) -> bool {
        if self.length + bytes.len() > self.buffer.len() {
            return false;
        }
        self.buffer
            .copy_within(self.caret..self.length, self.caret + bytes.len());
        self.buffer[self.caret..self.caret + bytes.len()].copy_from_slice(bytes);
        self.length += bytes.len();
        self.caret += bytes.len();
        self.goal = None;
        self.modified = true;
        self.reveal();
        true
    }

    fn remove(&mut self, at: usize) {
        self.buffer.copy_within(at + 1..self.length, at);
        self.length -= 1;
        self.goal = None;
        self.modified = true;
        self.reveal();
    }

    fn line_start(&self, offset: usize) -> usize {
        self.buffer[..offset]
            .iter()
            .rposition(|&byte| byte == NEWLINE)
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self, offset: usize) -> usize {
        self.buffer[offset..self.length]
            .iter()
            .position(|&byte| byte == NEWLINE)
            .map_or(self.length, |index| offset + index)
    }

    /// Byte offset of `column` on `line`, capped at the line end.
    fn offset(&self, line: usize, column: usize) -> usize {
        let mut start = 0;
        for _ in 0..line {
            match self.buffer[start..self.length]
                .iter()
                .position(|&byte| byte == NEWLINE)
            {
                Some(index) => start += index + 1,
                None => break,
            }
        }
        (start + column).min(self.line_end(start))
    }

    /// Scroll so the caret is inside the viewport.
    fn reveal(&mut self) {
        let (line, column) = self.caret();
        if line < self.top {
            self.top = line;
        } else if line >= self.top + self.rows {
            self.top = line + 1 - self.rows;
        }
        if column < self.left {
            self.left = column;
        } else if column >= self.left + self.columns {
            self.left = column + 1 - self.columns;
        }
    }
}

/// Decode UTF-8 `bytes` to character cells and line feeds and give them to
/// `emit` in pieces: CR LF and lone CR become LF, a tab becomes spaces and
/// any other character without a cell becomes `?`. `emit` returns false when
/// it is full, which marks the report truncated and stops.
fn normalize(bytes: &[u8], report: &mut LoadReport, mut emit: impl FnMut(&[u8]) -> bool) {
    let mut previous = 0;
    let mut marks = 0;
    crate::text::decode_all(bytes, |cell| {
        if report.truncated {
            return;
        }
        // The LF of a CR LF pair was already written for the CR.
        if core::mem::replace(&mut previous, cell) == RETURN && cell == NEWLINE {
            return;
        }
        let single = [cell];
        let normalized: &[u8] = match cell {
            NEWLINE => b"\n",
            RETURN => {
                report.converted = true;
                b"\n"
            }
            TAB => {
                report.converted = true;
                &b"    "[..TAB_WIDTH]
            }
            b'?' => {
                marks += 1;
                b"?"
            }
            cell if crate::text::is_printable(cell) => &single,
            _ => {
                report.converted = true;
                b"?"
            }
        };
        if !emit(normalized) {
            report.truncated = true;
        }
    });
    // A `?` the text did not hold stands for a character without a cell.
    if marks > bytes.iter().filter(|&&byte| byte == b'?').count() {
        report.converted = true;
    }
}
