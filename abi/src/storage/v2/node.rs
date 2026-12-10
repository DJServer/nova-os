//! B+-tree nodes of volume format version 2 (ADR 0126).
//!
//! A node fills one block. Bytes 0–1 hold the magic, byte 2 the level (zero
//! for a leaf), bytes 4–5 the item count and bytes 8–15 the generation that
//! wrote it. Items start at byte 16. A leaf item is a 17-byte key, a value
//! offset and a value length; values are packed down from the checksum. An
//! internal item is a 17-byte key and a child block address. The last four
//! bytes are a CRC-32C of the rest.

use super::{BLOCK_BYTES, Block, Error, Key, crc32c};

const MAGIC: [u8; 2] = *b"N2";
pub(super) const HEADER: usize = 16;
pub(super) const CRC_AT: usize = BLOCK_BYTES - 4;
const KEY_BYTES: usize = 17;
const LEAF_ITEM: usize = KEY_BYTES + 4;
const INTERNAL_ITEM: usize = KEY_BYTES + 8;
/// The most children of an internal node.
pub(super) const MAX_CHILDREN: usize = (CRC_AT - HEADER) / INTERNAL_ITEM;
/// The largest value of a leaf item. Two leaves always hold a full leaf's
/// items and one more of this size.
pub(super) const MAX_VALUE: usize = 256;
const LEAF_SPACE: usize = CRC_AT - HEADER;
const _: () = assert!(2 * (LEAF_ITEM + MAX_VALUE) < LEAF_SPACE / 2);

pub(super) fn seal(block: &mut Block) {
    let crc = crc32c(&block[..CRC_AT]);
    block[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
}

pub(super) fn sealed(block: &Block) -> bool {
    crc32c(&block[..CRC_AT]).to_le_bytes() == block[CRC_AT..]
}

pub(super) fn level(block: &Block) -> u8 {
    block[2]
}

pub(super) fn count(block: &Block) -> usize {
    usize::from(u16::from_le_bytes([block[4], block[5]]))
}

fn set_count(block: &mut Block, count: usize) {
    block[4..6].copy_from_slice(&(count as u16).to_le_bytes());
}

/// Start an empty node of `level`.
pub(super) fn empty(block: &mut Block, level: u8) {
    block.fill(0);
    block[..2].copy_from_slice(&MAGIC);
    block[2] = level;
}

pub(super) fn set_generation(block: &mut Block, generation: u64) {
    block[8..16].copy_from_slice(&generation.to_le_bytes());
}

fn encode_key(bytes: &mut [u8], key: Key) {
    bytes[..8].copy_from_slice(&key.id.to_le_bytes());
    bytes[8] = key.kind;
    bytes[9..17].copy_from_slice(&key.offset.to_le_bytes());
}

fn decode_key(bytes: &[u8]) -> Key {
    Key {
        id: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        kind: bytes[8],
        offset: u64::from_le_bytes(bytes[9..17].try_into().unwrap()),
    }
}

pub(super) fn leaf_key(block: &Block, index: usize) -> Key {
    let at = HEADER + index * LEAF_ITEM;
    decode_key(&block[at..at + KEY_BYTES])
}

pub(super) fn leaf_value(block: &Block, index: usize) -> &[u8] {
    let at = HEADER + index * LEAF_ITEM + KEY_BYTES;
    let offset = usize::from(u16::from_le_bytes([block[at], block[at + 1]]));
    let length = usize::from(u16::from_le_bytes([block[at + 2], block[at + 3]]));
    &block[offset..offset + length]
}

pub(super) fn internal_key(block: &Block, index: usize) -> Key {
    let at = HEADER + index * INTERNAL_ITEM;
    decode_key(&block[at..at + KEY_BYTES])
}

pub(super) fn child(block: &Block, index: usize) -> u64 {
    let at = HEADER + index * INTERNAL_ITEM + KEY_BYTES;
    u64::from_le_bytes(block[at..at + 8].try_into().unwrap())
}

pub(super) fn set_child(block: &mut Block, index: usize, address: u64) {
    let at = HEADER + index * INTERNAL_ITEM + KEY_BYTES;
    block[at..at + 8].copy_from_slice(&address.to_le_bytes());
}

/// The first key of a node.
pub(super) fn first_key(block: &Block) -> Key {
    if level(block) == 0 {
        leaf_key(block, 0)
    } else {
        internal_key(block, 0)
    }
}

/// The index of the leaf item with `key`, or where it would go.
pub(super) fn leaf_find(block: &Block, key: Key) -> Result<usize, usize> {
    let (mut low, mut high) = (0, count(block));
    while low < high {
        let middle = (low + high) / 2;
        match leaf_key(block, middle).cmp(&key) {
            core::cmp::Ordering::Less => low = middle + 1,
            core::cmp::Ordering::Greater => high = middle,
            core::cmp::Ordering::Equal => return Ok(middle),
        }
    }
    Err(low)
}

/// The child of an internal node whose subtree may hold `key`: the last
/// whose key is at most `key`, or the first.
pub(super) fn child_index(block: &Block, key: Key) -> usize {
    let (mut low, mut high) = (1, count(block));
    while low < high {
        let middle = (low + high) / 2;
        if internal_key(block, middle) <= key {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low - 1
}

/// Check a node read from the store: its checksum, magic, level, bounds and
/// key order.
pub(super) fn verify(block: &Block, level_expected: u8) -> Result<(), Error> {
    if !sealed(block) || block[..2] != MAGIC || level(block) != level_expected {
        return Err(Error::Invalid);
    }
    let items = count(block);
    if level_expected == 0 {
        let table_end = HEADER + items * LEAF_ITEM;
        if items == 0 || table_end > CRC_AT {
            return Err(Error::Invalid);
        }
        for index in 0..items {
            let at = HEADER + index * LEAF_ITEM + KEY_BYTES;
            let offset = usize::from(u16::from_le_bytes([block[at], block[at + 1]]));
            let length = usize::from(u16::from_le_bytes([block[at + 2], block[at + 3]]));
            if offset < table_end || offset + length > CRC_AT || length > MAX_VALUE {
                return Err(Error::Invalid);
            }
            if index > 0 && leaf_key(block, index - 1) >= leaf_key(block, index) {
                return Err(Error::Invalid);
            }
        }
    } else {
        if items == 0 || items > MAX_CHILDREN {
            return Err(Error::Invalid);
        }
        for index in 1..items {
            if internal_key(block, index - 1) >= internal_key(block, index) {
                return Err(Error::Invalid);
            }
        }
    }
    Ok(())
}

/// A change to one leaf item.
#[derive(Clone, Copy)]
pub(super) enum Change<'a> {
    Put(Key, &'a [u8]),
    Delete(Key),
}

/// Rebuild leaf `old` with `change` into `left`, and into `right` as well if
/// the items no longer fit one node. Return the number of items left and,
/// after a split, the first key of `right`.
pub(super) fn rebuild_leaf(
    old: &Block,
    change: Change<'_>,
    left: &mut Block,
    right: &mut Block,
) -> (usize, Option<Key>) {
    let items = count(old);
    let (target, put) = match change {
        Change::Put(key, value) => (key, Some(value)),
        Change::Delete(key) => (key, None),
    };
    // The items after the change, in key order.
    let changed = || {
        let mut index = 0;
        let mut inserted = put.is_none();
        core::iter::from_fn(move || {
            loop {
                if index < items {
                    let key = leaf_key(old, index);
                    if !inserted && target < key {
                        inserted = true;
                        return Some((target, put.unwrap()));
                    }
                    index += 1;
                    if key == target {
                        if let Some(value) = put {
                            inserted = true;
                            return Some((target, value));
                        }
                        continue;
                    }
                    return Some((key, leaf_value(old, index - 1)));
                }
                if !inserted {
                    inserted = true;
                    return Some((target, put.unwrap()));
                }
                return None;
            }
        })
    };
    let total: usize = changed().map(|(_, value)| LEAF_ITEM + value.len()).sum();
    let limit = if total <= LEAF_SPACE {
        total
    } else {
        total / 2
    };
    let mut writer = Writer::new(left, 0);
    let mut first_right = None;
    let mut used = 0;
    let mut right_block = Some(right);
    let mut right_writer: Option<Writer<'_>> = None;
    for (key, value) in changed() {
        let size = LEAF_ITEM + value.len();
        if right_writer.is_none() && (used + size <= limit || writer.count == 0) {
            writer.push(key, value);
            used += size;
        } else {
            let other = right_writer
                .get_or_insert_with(|| Writer::new(right_block.take().expect("one right node"), 0));
            if first_right.is_none() {
                first_right = Some(key);
            }
            other.push(key, value);
        }
    }
    let left_count = writer.finish();
    if let Some(other) = right_writer {
        other.finish();
    }
    (left_count, first_right)
}

struct Writer<'a> {
    block: &'a mut Block,
    count: usize,
    end: usize,
}

impl<'a> Writer<'a> {
    fn new(block: &'a mut Block, level: u8) -> Self {
        empty(block, level);
        Self {
            block,
            count: 0,
            end: CRC_AT,
        }
    }

    fn push(&mut self, key: Key, value: &[u8]) {
        let at = HEADER + self.count * LEAF_ITEM;
        assert!(
            at + LEAF_ITEM + value.len() <= self.end,
            "a leaf overflowed"
        );
        self.end -= value.len();
        self.block[self.end..self.end + value.len()].copy_from_slice(value);
        encode_key(&mut self.block[at..at + KEY_BYTES], key);
        let meta = at + KEY_BYTES;
        self.block[meta..meta + 2].copy_from_slice(&(self.end as u16).to_le_bytes());
        self.block[meta + 2..meta + 4].copy_from_slice(&(value.len() as u16).to_le_bytes());
        self.count += 1;
    }

    fn finish(self) -> usize {
        set_count(self.block, self.count);
        self.count
    }
}

/// Write an internal node of `level` with `entries` into `block`.
pub(super) fn write_internal(block: &mut Block, level: u8, entries: &[(Key, u64)]) {
    empty(block, level);
    for (index, &(key, address)) in entries.iter().enumerate() {
        let at = HEADER + index * INTERNAL_ITEM;
        encode_key(&mut block[at..at + KEY_BYTES], key);
        set_child(block, index, address);
    }
    set_count(block, entries.len());
}

/// Insert child `address` with `key` at `index` of an internal node that has
/// room.
pub(super) fn insert_child(block: &mut Block, index: usize, key: Key, address: u64) {
    let items = count(block);
    assert!(items < MAX_CHILDREN);
    let at = HEADER + index * INTERNAL_ITEM;
    let end = HEADER + items * INTERNAL_ITEM;
    block.copy_within(at..end, at + INTERNAL_ITEM);
    encode_key(&mut block[at..at + KEY_BYTES], key);
    set_child(block, index, address);
    set_count(block, items + 1);
}

/// Remove the child at `index` of an internal node.
pub(super) fn remove_child(block: &mut Block, index: usize) {
    let items = count(block);
    let at = HEADER + index * INTERNAL_ITEM;
    let end = HEADER + items * INTERNAL_ITEM;
    block.copy_within(at + INTERNAL_ITEM..end, at);
    block[end - INTERNAL_ITEM..end].fill(0);
    set_count(block, items - 1);
}

/// Split a full internal node `block`, inserting child `address` with `key`
/// at `index` first: the lower half stays in `block` and the upper half goes
/// to `right`. Return the first key of `right`.
pub(super) fn split_internal(
    block: &mut Block,
    right: &mut Block,
    index: usize,
    key: Key,
    address: u64,
) -> Key {
    let level = level(block);
    let items = count(block);
    let mut entries = [(Key::MIN, 0_u64); MAX_CHILDREN + 1];
    let mut length = 0;
    for position in 0..items {
        if position == index {
            entries[length] = (key, address);
            length += 1;
        }
        entries[length] = (internal_key(block, position), child(block, position));
        length += 1;
    }
    if index == items {
        entries[length] = (key, address);
        length += 1;
    }
    let half = length / 2;
    write_internal(block, level, &entries[..half]);
    write_internal(right, level, &entries[half..length]);
    entries[half].0
}
