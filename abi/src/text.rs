//! On-screen text cells (docs/adr/gui-cyrillic.md).
//!
//! Text widgets keep one byte per character cell: printable ASCII and the
//! Russian letters of Windows-1251, 0xC0 to 0xFF for А to я, 0xA8 for Ё and
//! 0xB8 for ё. Files, program input and program output use UTF-8, and the
//! widgets convert at those boundaries.

/// Windows-1251 Ё.
pub const CAPITAL_YO: u8 = 0xa8;
/// Windows-1251 ё.
pub const SMALL_YO: u8 = 0xb8;
/// What a character without a cell becomes.
pub const REPLACEMENT: u8 = b'?';

/// Whether `cell` is a printable character cell.
pub const fn is_printable(cell: u8) -> bool {
    matches!(cell, b' '..=b'~' | CAPITAL_YO | SMALL_YO | 0xc0..=0xff)
}

/// The cell of `character`, if it has one.
pub const fn cell(character: char) -> Option<u8> {
    match character as u32 {
        code @ 0x20..=0x7e => Some(code as u8),
        code @ 0x410..=0x44f => Some((code - 0x410 + 0xc0) as u8),
        0x401 => Some(CAPITAL_YO),
        0x451 => Some(SMALL_YO),
        _ => None,
    }
}

/// The character of printable `cell`.
pub const fn character(cell: u8) -> Option<char> {
    let code = match cell {
        b' '..=b'~' => cell as u32,
        0xc0..=0xff => cell as u32 - 0xc0 + 0x410,
        CAPITAL_YO => 0x401,
        SMALL_YO => 0x451,
        _ => return None,
    };
    char::from_u32(code)
}

/// The UTF-8 encoding of `cell`: one byte for ASCII and two for a Russian
/// letter. A line feed stays a line feed; other cells give nothing.
pub fn encode(cell: u8, output: &mut [u8; 2]) -> &[u8] {
    if cell == b'\n' {
        output[0] = cell;
        return &output[..1];
    }
    match character(cell) {
        Some(character) => character.encode_utf8(output).as_bytes(),
        None => &[],
    }
}

/// Encode `cells` as UTF-8 into `output` and return the bytes written. It
/// stops before a character that does not fit.
pub fn encode_all(cells: &[u8], output: &mut [u8]) -> usize {
    let mut length = 0;
    for &cell in cells {
        let mut buffer = [0; 2];
        let bytes = encode(cell, &mut buffer);
        let Some(slot) = output.get_mut(length..length + bytes.len()) else {
            break;
        };
        slot.copy_from_slice(bytes);
        length += bytes.len();
    }
    length
}

/// A UTF-8 decoder that keeps a character split between two writes.
#[derive(Default)]
pub struct Decoder {
    bytes: [u8; 4],
    length: u8,
    needed: u8,
}

impl Decoder {
    /// Decode one byte into cells for `sink`: none while a character is
    /// incomplete, one when it ends, and `REPLACEMENT` for each character
    /// without a cell and each invalid byte. A byte that interrupts a
    /// character replaces the interrupted one and is then decoded afresh.
    pub fn push(&mut self, byte: u8, sink: &mut impl FnMut(u8)) {
        if self.needed != 0 {
            if byte & 0xc0 == 0x80 {
                self.bytes[usize::from(self.length)] = byte;
                self.length += 1;
                if self.length == self.needed {
                    let length = usize::from(self.length);
                    self.needed = 0;
                    self.length = 0;
                    let cell = core::str::from_utf8(&self.bytes[..length])
                        .ok()
                        .and_then(|text| text.chars().next())
                        .and_then(cell)
                        .unwrap_or(REPLACEMENT);
                    sink(cell);
                }
                return;
            }
            self.needed = 0;
            self.length = 0;
            sink(REPLACEMENT);
        }
        let needed = match byte {
            0x00..=0x7f => return sink(byte),
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return sink(REPLACEMENT),
        };
        self.bytes[0] = byte;
        self.length = 1;
        self.needed = needed;
    }

    /// End the text: an incomplete character becomes `REPLACEMENT`.
    pub fn finish(&mut self, sink: &mut impl FnMut(u8)) {
        if core::mem::take(&mut self.needed) != 0 {
            self.length = 0;
            sink(REPLACEMENT);
        }
    }
}

/// Decode whole UTF-8 `bytes` into cells for `sink`.
pub fn decode_all(bytes: &[u8], mut sink: impl FnMut(u8)) {
    let mut decoder = Decoder::default();
    for &byte in bytes {
        decoder.push(byte, &mut sink);
    }
    decoder.finish(&mut sink);
}
