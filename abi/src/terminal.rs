//! Bounded terminal input, output and path handling shared with host tests.

use crate::{
    keyboard::NavigationKey,
    text::{self, Decoder},
    vfs::MAX_PATH,
};

pub const LINE_BYTES: usize = MAX_PATH + 8;
pub const COLUMNS: usize = 100;

pub struct Input {
    bytes: [u8; LINE_BYTES],
    length: usize,
    caret: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            bytes: [0; LINE_BYTES],
            length: 0,
            caret: 0,
        }
    }
}

impl Input {
    pub fn text(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn place_caret(&mut self, position: usize) -> bool {
        let next = position.min(self.length);
        core::mem::replace(&mut self.caret, next) != next
    }

    pub fn clear(&mut self) {
        self.length = 0;
        self.caret = 0;
    }

    pub fn key(&mut self, byte: u8) -> bool {
        match byte {
            byte if text::is_printable(byte) && self.length < LINE_BYTES => {
                self.bytes
                    .copy_within(self.caret..self.length, self.caret + 1);
                self.bytes[self.caret] = byte;
                self.length += 1;
                self.caret += 1;
            }
            8 | 0x7f if self.caret > 0 => {
                self.caret -= 1;
                self.delete();
            }
            _ => return false,
        }
        true
    }

    /// Move the caret, or delete after it. A selecting key moves the caret
    /// as the plain key does: a line has no selection.
    pub fn navigate(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;

        let next = match key.plain() {
            Left => self.caret.saturating_sub(1),
            Right => (self.caret + 1).min(self.length),
            Home => 0,
            End => self.length,
            Delete if self.caret < self.length => {
                self.delete();
                return true;
            }
            _ => return false,
        };
        self.place_caret(next)
    }

    fn delete(&mut self) {
        self.bytes
            .copy_within(self.caret + 1..self.length, self.caret);
        self.length -= 1;
    }

    /// Replace the line with `text`, cut to the line's capacity and to
    /// printable ASCII, with the caret at its end.
    pub fn set(&mut self, text: &[u8]) {
        self.clear();
        for &byte in text.iter().take(LINE_BYTES) {
            if text::is_printable(byte) {
                self.bytes[self.length] = byte;
                self.length += 1;
            }
        }
        self.caret = self.length;
    }

    /// Insert printable `text` at the caret, as far as it fits.
    pub fn insert(&mut self, text: &[u8]) -> bool {
        let mut changed = false;
        for &byte in text {
            changed |= text::is_printable(byte) && self.key(byte);
        }
        changed
    }

    /// Delete `start..end` and put the caret at `start`.
    fn remove(&mut self, start: usize, end: usize) -> bool {
        if start >= end {
            return false;
        }
        self.bytes.copy_within(end..self.length, start);
        self.length -= end - start;
        self.caret = start;
        true
    }

    /// Ctrl+U: delete from the start of the line to the caret.
    pub fn delete_to_start(&mut self) -> bool {
        self.remove(0, self.caret)
    }

    /// Ctrl+K: delete from the caret to the end of the line.
    pub fn delete_to_end(&mut self) -> bool {
        self.remove(self.caret, self.length)
    }

    /// Ctrl+W: delete the word before the caret and the spaces after it.
    pub fn delete_word(&mut self) -> bool {
        let text = &self.bytes[..self.caret];
        let end = text
            .iter()
            .rposition(|&byte| byte != b' ')
            .map_or(0, |i| i + 1);
        let start = text[..end]
            .iter()
            .rposition(|&byte| byte == b' ')
            .map_or(0, |i| i + 1);
        self.remove(start, self.caret)
    }

    /// The word that ends at the caret: from the space before it, or the
    /// line's start, and its offset.
    pub fn word_at_caret(&self) -> (usize, &[u8]) {
        let text = &self.bytes[..self.caret];
        let start = text
            .iter()
            .rposition(|&byte| byte == b' ')
            .map_or(0, |i| i + 1);
        (start, &text[start..])
    }
}

/// The number of bytes `a` and `b` share at their start.
pub fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

pub const HISTORY_BYTES: usize = 2048;

/// Entered command lines, oldest first, in a fixed buffer that drops the
/// oldest lines when full. Up and Down walk it; the line being edited before
/// the walk comes back after the newest.
pub struct History {
    bytes: [u8; HISTORY_BYTES],
    length: usize,
    /// How many lines back from the newest the shown line is; zero when
    /// the walk is not active.
    back: usize,
    draft: [u8; LINE_BYTES],
    draft_length: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            bytes: [0; HISTORY_BYTES],
            length: 0,
            back: 0,
            draft: [0; LINE_BYTES],
            draft_length: 0,
        }
    }
}

impl History {
    fn lines(&self) -> impl DoubleEndedIterator<Item = &[u8]> {
        self.bytes[..self.length]
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
    }

    pub fn len(&self) -> usize {
        self.lines().count()
    }

    /// The recorded lines, each ended by a line feed, for saving.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// Replace the lines with saved `bytes`, as `bytes` returned them.
    /// Lines past the capacity are dropped from the oldest.
    pub fn restore(&mut self, bytes: &[u8]) {
        self.length = 0;
        self.back = 0;
        for line in bytes.split(|&byte| byte == b'\n') {
            let _ = self.push(line);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Record `line`, unless it is blank or repeats the newest line, and end
    /// any walk. Return whether it was recorded.
    pub fn push(&mut self, line: &[u8]) -> bool {
        self.back = 0;
        let line = line.trim_ascii();
        if line.is_empty() || line.len() >= HISTORY_BYTES || self.lines().next_back() == Some(line)
        {
            return false;
        }
        let needed = line.len() + 1;
        while self.length + needed > HISTORY_BYTES {
            let first = self.bytes[..self.length]
                .iter()
                .position(|&byte| byte == b'\n')
                .map_or(self.length, |i| i + 1);
            self.bytes.copy_within(first..self.length, 0);
            self.length -= first;
        }
        self.bytes[self.length..self.length + line.len()].copy_from_slice(line);
        self.bytes[self.length + line.len()] = b'\n';
        self.length += needed;
        true
    }

    /// Show the line before the shown one in `input`, saving the edited line
    /// when the walk starts. Return whether the input changed.
    pub fn older(&mut self, input: &mut Input) -> bool {
        if self.back >= self.len() {
            return false;
        }
        if self.back == 0 {
            let text = input.text();
            self.draft[..text.len()].copy_from_slice(text);
            self.draft_length = text.len();
        }
        self.back += 1;
        self.show(input);
        true
    }

    /// Show the line after the shown one, or the saved line after the newest.
    pub fn newer(&mut self, input: &mut Input) -> bool {
        if self.back == 0 {
            return false;
        }
        self.back -= 1;
        self.show(input);
        true
    }

    fn show(&self, input: &mut Input) {
        match self.back {
            0 => input.set(&self.draft[..self.draft_length]),
            back => {
                let line = self.lines().nth_back(back - 1).unwrap_or_default();
                input.set(line);
            }
        }
    }

    /// The recorded lines, oldest first.
    pub fn entries(&self) -> impl Iterator<Item = &[u8]> {
        self.lines()
    }
}

/// A circular byte transcript whose rows wrap at the current viewport width.
pub struct Transcript<'a> {
    bytes: &'a mut [u8],
    first: usize,
    length: usize,
    /// A UTF-8 character that one write split from the next.
    decoder: Decoder,
}

impl<'a> Transcript<'a> {
    pub fn new(bytes: &'a mut [u8]) -> Self {
        assert!(!bytes.is_empty());
        Self {
            bytes,
            first: 0,
            length: 0,
            decoder: Decoder::default(),
        }
    }

    pub fn clear(&mut self) {
        self.first = 0;
        self.length = 0;
    }

    /// Append UTF-8 text, such as a program's output or a file. Characters
    /// without a cell (`crate::text`) show as `?`.
    pub fn write(&mut self, bytes: &[u8]) {
        let mut decoder = core::mem::take(&mut self.decoder);
        for &byte in bytes {
            decoder.push(byte, &mut |cell| self.write_cell(cell));
        }
        self.decoder = decoder;
    }

    /// Append character cells, such as a typed line.
    pub fn write_cells(&mut self, cells: &[u8]) {
        for &cell in cells {
            self.write_cell(cell);
        }
    }

    fn write_cell(&mut self, cell: u8) {
        match cell {
            b'\r' => {}
            b'\t' => {
                for _ in 0..4 {
                    self.push(b' ');
                }
            }
            b'\n' => self.push(cell),
            cell if text::is_printable(cell) => self.push(cell),
            _ => self.push(b'?'),
        }
    }

    fn push(&mut self, byte: u8) {
        let capacity = self.bytes.len();
        let index = (self.first + self.length) % capacity;
        self.bytes[index] = byte;
        if self.length == capacity {
            self.first = (self.first + 1) % capacity;
        } else {
            self.length += 1;
        }
    }

    fn byte(&self, index: usize) -> Option<u8> {
        (index < self.length).then(|| self.bytes[(self.first + index) % self.bytes.len()])
    }

    pub fn rows(&self, columns: usize) -> impl Iterator<Item = Row> + '_ {
        let columns = columns.clamp(1, COLUMNS);
        let mut index = 0;
        core::iter::from_fn(move || {
            self.byte(index)?;
            let mut row = Row {
                bytes: [b' '; COLUMNS],
                length: 0,
                continues: false,
            };
            while let Some(byte) = self.byte(index) {
                if byte == b'\n' {
                    index += 1;
                    break;
                }
                if row.length == columns {
                    row.continues = true;
                    break;
                }
                row.bytes[row.length] = byte;
                row.length += 1;
                index += 1;
            }
            Some(row)
        })
    }
}

pub struct Row {
    bytes: [u8; COLUMNS],
    length: usize,
    /// The line goes on in the next row: it was wrapped, not ended.
    continues: bool,
}

impl Row {
    pub fn text(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// Whether the next row continues this row's line.
    pub fn continues(&self) -> bool {
        self.continues
    }
}
