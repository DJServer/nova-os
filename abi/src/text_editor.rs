//! A multi-line plain-text editor over a caller-owned buffer, used by the
//! Desktop Files editor. Text is printable ASCII and line feeds. The model
//! keeps the caret visible in a viewport of rows and columns by scrolling
//! vertically and horizontally; it does not wrap lines. A selection runs
//! from an anchor to the caret; typing replaces it (docs/adr/gui-clipboard.md).
//! An editor made with a journal can undo and redo its edits; typed
//! characters and Backspace or Delete runs undo a word at a time
//! (docs/adr/gui-undo-wheel.md).

use crate::{
    edit_history::{History, Record},
    keyboard::NavigationKey,
};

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
    history: History<'a>,
    /// Actions applied since the text was loaded, less those undone: a
    /// label for the current text.
    depth: usize,
    /// `depth` when the text was loaded or last saved, unless that text can
    /// no longer be reached by undo or redo.
    saved: Option<usize>,
    /// Whether the action under way has recorded an edit, so its next edit
    /// joins that record; and whether it lost one to a full journal, so
    /// the rest is not recorded either.
    recorded: bool,
    lost: bool,
    /// The caret after the last single-key edit and its kind, which the
    /// next one of that kind can extend when it starts there.
    chain: Option<(usize, Run)>,
}

impl<'a> TextEditor<'a> {
    /// An editor without undo.
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self::with_history(buffer, &mut [])
    }

    /// An editor that keeps undo and redo records in `journal`. Each record
    /// takes the bytes it inserted or removed and 18 more; the oldest go
    /// first when it is full.
    pub fn with_history(buffer: &'a mut [u8], journal: &'a mut [u8]) -> Self {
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
            history: History::new(journal),
            depth: 0,
            saved: Some(0),
            recorded: false,
            lost: false,
            chain: None,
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
        self.history.clear();
        self.depth = 0;
        self.saved = Some(0);
        self.chain = None;
        report
    }

    /// Paste UTF-8 `bytes` at the caret in place of the selection,
    /// normalized as `load` does. Text beyond the capacity is dropped.
    pub fn paste(&mut self, bytes: &[u8]) -> LoadReport {
        self.begin();
        self.erase_selection();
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
            self.log(true, at, count, None);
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
        self.begin();
        self.erase_selection()
    }

    fn erase_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.log(false, start, end - start, None);
        self.buffer.copy_within(end..self.length, start);
        self.length -= end - start;
        self.caret = start;
        self.anchor = None;
        self.goal = None;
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

    /// Whether the text differs from the loaded or last saved text, as far
    /// as the edits since then tell.
    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.depth)
    }

    /// Record that the current text was saved.
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.depth);
        self.chain = None;
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Undo the last action. Return whether there was one.
    pub fn undo(&mut self) -> bool {
        self.chain = None;
        let mut undone = false;
        while let Some((record, payload)) = self.history.undo() {
            undone = true;
            if record.insert {
                self.buffer
                    .copy_within(record.at + record.len..self.length, record.at);
                self.length -= record.len;
                self.caret = record.at;
            } else {
                splice(self.buffer, &mut self.length, record.at, payload);
                self.caret = record.at + record.len;
            }
            if !record.joined {
                break;
            }
        }
        if undone {
            self.depth -= 1;
            self.settle();
        }
        undone
    }

    /// Redo the last undone action. Return whether there was one.
    pub fn redo(&mut self) -> bool {
        self.chain = None;
        let mut redone = false;
        while let Some(record) = self.history.redo_top() {
            if redone && !record.joined {
                break;
            }
            let (record, payload) = self.history.redo().expect("a redo record");
            redone = true;
            if record.insert {
                splice(self.buffer, &mut self.length, record.at, payload);
                self.caret = record.at + record.len;
            } else {
                self.buffer
                    .copy_within(record.at + record.len..self.length, record.at);
                self.length -= record.len;
                self.caret = record.at;
            }
        }
        if redone {
            self.depth += 1;
            self.settle();
        }
        redone
    }

    fn settle(&mut self) {
        self.anchor = None;
        self.goal = None;
        self.reveal();
    }

    /// Scroll the view by `lines`, down when positive, without moving the
    /// caret: a wheel turn. The last line stops at the bottom row.
    pub fn scroll_lines(&mut self, lines: isize) -> bool {
        let last = self.lines().saturating_sub(self.rows);
        let top = self.top.saturating_add_signed(lines).min(last);
        core::mem::replace(&mut self.top, top) != top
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
        self.begin();
        match byte {
            BACKSPACE | DELETE if self.erase_selection() => true,
            byte if crate::text::is_printable(byte) => self.replace_selection(&[byte]),
            NEWLINE | RETURN => self.replace_selection(b"\n"),
            TAB => {
                self.erase_selection();
                let column = self.caret().1;
                let spaces = TAB_WIDTH - column % TAB_WIDTH;
                self.insert(&b"    "[..spaces])
            }
            BACKSPACE | DELETE if self.caret != 0 => {
                self.caret -= 1;
                self.remove(self.caret, self.caret + 1);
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
        self.begin();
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
                Delete => return self.erase_selection(),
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
                self.remove(self.caret, self.caret);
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
        let removed = self.erase_selection();
        self.insert(bytes) || removed
    }

    fn insert(&mut self, bytes: &[u8]) -> bool {
        if self.length + bytes.len() > self.buffer.len() {
            return false;
        }
        let at = self.caret;
        // A lone typed character can extend the run before it.
        let single = (bytes.len() == 1 && !self.recorded).then_some((at, Run::Typing));
        splice(self.buffer, &mut self.length, at, bytes);
        self.caret += bytes.len();
        self.log(true, at, bytes.len(), single);
        self.goal = None;
        self.reveal();
        true
    }

    /// Remove the byte at `at`, which a caret at `from` deleted: Backspace
    /// from after it, Delete from before it.
    fn remove(&mut self, at: usize, from: usize) {
        let run = if from == at {
            Run::Delete
        } else {
            Run::Backspace
        };
        self.log(false, at, 1, Some((from, run)));
        self.buffer.copy_within(at + 1..self.length, at);
        self.length -= 1;
        self.goal = None;
        self.reveal();
    }

    /// Start a user action: its edits undo together.
    fn begin(&mut self) {
        self.recorded = false;
        self.lost = false;
    }

    /// Record an edit of `len` bytes at `at`: after an insertion, or before
    /// a removal while the bytes are still there. A single-key edit made
    /// with the caret at `chain` extends the previous record of its kind
    /// when it continues it: typing within a word, or a run of Backspace or
    /// Delete.
    fn log(&mut self, insert: bool, at: usize, len: usize, chain: Option<(usize, Run)>) {
        let bytes = &self.buffer[at..at + len];
        let caret = if insert { at + len } else { at };
        let run = chain.map(|(_, run)| run);
        let extends = chain.is_some()
            && self.chain == chain
            && self.saved != Some(self.depth)
            && !self.history.can_redo()
            && self.history.top().is_some_and(|top| {
                let last = self.history.top_payload().last().copied();
                match run {
                    Some(Run::Typing) => {
                        top.insert
                            && top.at + top.len == at
                            && bytes[0] != NEWLINE
                            && last != Some(NEWLINE)
                            && !(last == Some(b' ') && bytes[0] != b' ')
                    }
                    Some(Run::Backspace) => !top.insert && at + len == top.at,
                    Some(Run::Delete) => !top.insert && at == top.at,
                    None => false,
                }
            });
        if extends {
            let front = (run == Some(Run::Backspace)).then_some(at);
            if self.history.extend_top(bytes, front) {
                self.chain = run.map(|run| (caret, run));
                return;
            }
        }
        self.chain = run.map(|run| (caret, run));
        if !self.recorded {
            self.depth += 1;
            if self.saved.is_some_and(|saved| saved >= self.depth) {
                // The saved text was undone and is now out of reach.
                self.saved = None;
            }
        }
        if !self.lost {
            let record = Record {
                insert,
                joined: self.recorded,
                at,
                len,
            };
            self.lost = !self.history.push(record, bytes);
        }
        self.recorded = true;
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

/// A run of single-key edits that undo together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Run {
    Typing,
    Backspace,
    Delete,
}

/// Insert `bytes` at `at` in the first `length` bytes of `buffer`, which
/// has room for them.
fn splice(buffer: &mut [u8], length: &mut usize, at: usize, bytes: &[u8]) {
    buffer.copy_within(at..*length, at + bytes.len());
    buffer[at..at + bytes.len()].copy_from_slice(bytes);
    *length += bytes.len();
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
