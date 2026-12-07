//! The text model of the notes window application: two lines of printable
//! characters edited with the keys the desktop routes to its client.

/// Lines a note holds.
pub const LINES: usize = 2;
/// Characters per line: the width of a surface in 6-pixel cells, less the
/// margins.
pub const COLUMNS: usize = 15;

const ENTER: u8 = b'\n';
const RETURN: u8 = b'\r';
const BACKSPACE: u8 = 8;
const DELETE: u8 = 0x7f;

/// A note and its cursor, which is always at the end of the current line.
/// Notes compare by their visible lines and cursor line.
#[derive(Clone, Debug, Default)]
pub struct Notes {
    text: [[u8; COLUMNS]; LINES],
    lengths: [usize; LINES],
    line: usize,
}

impl Notes {
    pub const fn new() -> Self {
        Self {
            text: [[0; COLUMNS]; LINES],
            lengths: [0; LINES],
            line: 0,
        }
    }

    /// Apply one key byte. Return whether the note changed.
    ///
    /// Printable bytes append to the current line while it has room. Enter
    /// moves to the next line while there is one. Backspace deletes the last
    /// character of the current line, or moves back to the end of the
    /// previous line from an empty one.
    pub fn key(&mut self, byte: u8) -> bool {
        let length = &mut self.lengths[self.line];
        match byte {
            b' '..=b'~' if *length < COLUMNS => {
                self.text[self.line][*length] = byte;
                *length += 1;
            }
            ENTER | RETURN if self.line + 1 < LINES => self.line += 1,
            BACKSPACE | DELETE if *length != 0 => *length -= 1,
            BACKSPACE | DELETE if self.line != 0 => self.line -= 1,
            _ => return false,
        }
        true
    }

    /// The characters of line `index`.
    pub fn line(&self, index: usize) -> &[u8] {
        &self.text[index][..self.lengths[index]]
    }

    /// The line the cursor is on.
    pub fn current(&self) -> usize {
        self.line
    }
}

impl PartialEq for Notes {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line && (0..LINES).all(|index| self.line(index) == other.line(index))
    }
}

impl Eq for Notes {}
