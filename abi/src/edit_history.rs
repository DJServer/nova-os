//! Undo and redo records for `crate::text_editor`, kept in a caller-owned
//! journal (docs/adr/gui-undo-wheel.md).
//!
//! The undo stack grows up from the journal's start and the redo stack down
//! from its end. A record is a header, the bytes the edit inserted or
//! removed, and a copy of the header as a trailer, so either stack can read
//! its top record. Undo moves a record to the redo stack and redo moves it
//! back; a record keeps its size, so a move always fits. A new edit empties
//! the redo stack and drops the oldest undo records until it fits.

/// Flags, start offset and length, each offset and length little-endian.
const HEADER: usize = 9;
/// The record inserted its bytes; otherwise it removed them.
const INSERT: u8 = 1;
/// Undo and redo apply this record together with the record below it in
/// the undo stack: the parts of one action, such as a paste over a
/// selection.
const JOINED: u8 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Record {
    pub insert: bool,
    pub joined: bool,
    pub at: usize,
    pub len: usize,
}

impl Record {
    fn size(self) -> usize {
        2 * HEADER + self.len
    }

    fn encode(self) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header[0] = if self.insert { INSERT } else { 0 } | if self.joined { JOINED } else { 0 };
        header[1..5].copy_from_slice(&(self.at as u32).to_le_bytes());
        header[5..9].copy_from_slice(&(self.len as u32).to_le_bytes());
        header
    }

    fn decode(header: &[u8]) -> Self {
        let word = |range: core::ops::Range<usize>| {
            u32::from_le_bytes(header[range].try_into().expect("four bytes")) as usize
        };
        Self {
            insert: header[0] & INSERT != 0,
            joined: header[0] & JOINED != 0,
            at: word(1..5),
            len: word(5..9),
        }
    }
}

pub(crate) struct History<'a> {
    bytes: &'a mut [u8],
    /// End of the undo stack.
    undo: usize,
    /// Start of the redo stack.
    redo: usize,
}

impl<'a> History<'a> {
    pub fn new(bytes: &'a mut [u8]) -> Self {
        let redo = bytes.len();
        Self {
            bytes,
            undo: 0,
            redo,
        }
    }

    pub fn clear(&mut self) {
        self.undo = 0;
        self.redo = self.bytes.len();
    }

    pub fn clear_redo(&mut self) {
        self.redo = self.bytes.len();
    }

    pub fn can_undo(&self) -> bool {
        self.undo != 0
    }

    pub fn can_redo(&self) -> bool {
        self.redo != self.bytes.len()
    }

    /// The top undo record.
    pub fn top(&self) -> Option<Record> {
        self.can_undo()
            .then(|| Record::decode(&self.bytes[self.undo - HEADER..self.undo]))
    }

    /// The top redo record.
    pub fn redo_top(&self) -> Option<Record> {
        self.can_redo()
            .then(|| Record::decode(&self.bytes[self.redo..self.redo + HEADER]))
    }

    /// The bytes of the top undo record.
    pub fn top_payload(&self) -> &[u8] {
        let record = self.top().expect("an undo record");
        &self.bytes[self.undo - HEADER - record.len..self.undo - HEADER]
    }

    /// Push a record with its bytes onto the emptied redo stack's side,
    /// dropping the oldest actions to make room. Return false, with the
    /// history cleared, when the record is larger than the journal.
    pub fn push(&mut self, record: Record, payload: &[u8]) -> bool {
        debug_assert_eq!(record.len, payload.len());
        self.clear_redo();
        if record.size() > self.bytes.len() {
            self.clear();
            return false;
        }
        while self.undo + record.size() > self.redo {
            self.drop_oldest();
        }
        let header = record.encode();
        let start = self.undo;
        self.bytes[start..start + HEADER].copy_from_slice(&header);
        self.bytes[start + HEADER..start + HEADER + payload.len()].copy_from_slice(payload);
        self.bytes[start + HEADER + payload.len()..start + record.size()].copy_from_slice(&header);
        self.undo += record.size();
        true
    }

    /// Add bytes to the top undo record: at its end, or at its start with
    /// its offset moved back to `at`. Return false when they do not fit; the
    /// record is then unchanged.
    pub fn extend_top(&mut self, bytes: &[u8], front: Option<usize>) -> bool {
        let Some(mut record) = self.top() else {
            return false;
        };
        if self.undo + bytes.len() > self.redo {
            return false;
        }
        let start = self.undo - record.size();
        let payload = start + HEADER;
        let end = payload + record.len;
        if let Some(at) = front {
            self.bytes.copy_within(payload..end, payload + bytes.len());
            self.bytes[payload..payload + bytes.len()].copy_from_slice(bytes);
            record.at = at;
        } else {
            self.bytes[end..end + bytes.len()].copy_from_slice(bytes);
        }
        record.len += bytes.len();
        let header = record.encode();
        self.bytes[start..payload].copy_from_slice(&header);
        let trailer = payload + record.len;
        self.bytes[trailer..trailer + HEADER].copy_from_slice(&header);
        self.undo = trailer + HEADER;
        true
    }

    /// Move the top undo record to the redo stack. Return it with its bytes.
    pub fn undo(&mut self) -> Option<(Record, &[u8])> {
        let record = self.top()?;
        let size = record.size();
        self.bytes
            .copy_within(self.undo - size..self.undo, self.redo - size);
        self.undo -= size;
        self.redo -= size;
        let payload = self.redo + HEADER;
        Some((record, &self.bytes[payload..payload + record.len]))
    }

    /// Move the top redo record back to the undo stack. Return it with its
    /// bytes.
    pub fn redo(&mut self) -> Option<(Record, &[u8])> {
        let record = self.redo_top()?;
        let size = record.size();
        self.bytes
            .copy_within(self.redo..self.redo + size, self.undo);
        self.undo += size;
        self.redo += size;
        let payload = self.undo - size + HEADER;
        Some((record, &self.bytes[payload..payload + record.len]))
    }

    /// Drop the oldest action: the bottom record and the joined records
    /// above it.
    fn drop_oldest(&mut self) {
        let mut end = 0;
        loop {
            end += Record::decode(&self.bytes[end..end + HEADER]).size();
            if end == self.undo || !Record::decode(&self.bytes[end..end + HEADER]).joined {
                break;
            }
        }
        self.bytes.copy_within(end..self.undo, 0);
        self.undo -= end;
    }
}
