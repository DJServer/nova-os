//! A multi-line plain-text editor over a caller-owned buffer, used by the
//! Desktop Files editor. Text is printable ASCII and line feeds. The model
//! keeps the caret visible in a viewport of rows and columns by scrolling
//! vertically and horizontally; it does not wrap lines.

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
        let mut previous = 0;
        let mut marks = 0;
        crate::text::decode_all(bytes, |cell| {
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
            if report.truncated || length + normalized.len() > buffer.len() {
                report.truncated = true;
                return;
            }
            buffer[length..length + normalized.len()].copy_from_slice(normalized);
            length += normalized.len();
        });
        // A `?` the file did not hold stands for a character without a cell.
        if marks > bytes.iter().filter(|&&byte| byte == b'?').count() {
            report.converted = true;
        }
        self.length = length;
        self.caret = 0;
        self.goal = None;
        self.top = 0;
        self.left = 0;
        self.modified = false;
        report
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
            byte if crate::text::is_printable(byte) => self.insert(&[byte]),
            NEWLINE | RETURN => self.insert(b"\n"),
            TAB => {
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

    /// Move the caret, or delete the byte after it.
    pub fn navigation_key(&mut self, key: NavigationKey) -> bool {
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
