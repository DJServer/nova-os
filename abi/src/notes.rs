//! The text model of the notes window application: two lines of printable
//! characters edited with the keys the desktop routes to its client.

use crate::keyboard::NavigationKey;

/// Lines a note holds.
pub const LINES: usize = 2;
/// Characters per line: the width of a surface in 6-pixel cells, less the
/// margins.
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
            b' '..=b'~' if length < COLUMNS => {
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
            Home => (line, 0),
            End => (line, length),
            Delete if column < length => {
                self.remove_at(column);
                return true;
            }
            Delete => return false,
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
