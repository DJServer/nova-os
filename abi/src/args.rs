use crate::{
    FRAME_SIZE,
    ramfs::{MAX_NAME, valid_name},
    user::{STACK_BASE, STACK_TOP},
};

pub const MAX_ARGUMENT_BYTES: usize = 64;
pub const MAX_ARGUMENTS: usize = 8;
const WORD_BYTES: usize = size_of::<u64>();
const STACK_ALIGN: usize = 16;
const MAX_STACK_BYTES: usize =
    ((MAX_ARGUMENTS + 3) * WORD_BYTES + MAX_NAME + 1 + MAX_ARGUMENT_BYTES + 1)
        .next_multiple_of(STACK_ALIGN);
const _: () = assert!(MAX_STACK_BYTES < FRAME_SIZE as usize);

pub struct InitialStack {
    bytes: [u8; MAX_STACK_BYTES],
    length: usize,
}

impl InitialStack {
    pub fn build(name: &str, line: &[u8]) -> Option<Self> {
        if !valid_name(name)
            || line.len() > MAX_ARGUMENT_BYTES
            || !line.iter().all(|&byte| (b' '..=b'~').contains(&byte))
        {
            return None;
        }
        let words = line
            .split(|&byte| byte == b' ')
            .filter(|word| !word.is_empty());
        let argv = core::iter::once(name.as_bytes()).chain(words);
        let argc = argv.clone().count();
        if argc > MAX_ARGUMENTS + 1 {
            return None;
        }

        let header = (argc + 2) * WORD_BYTES;
        let strings = argv.clone().map(|arg| arg.len() + 1).sum::<usize>();
        let length = (header + strings).next_multiple_of(STACK_ALIGN);
        let mut stack = Self {
            bytes: [0; MAX_STACK_BYTES],
            length,
        };
        stack.write_word(0, argc as u64);
        let mut offset = header;
        for (index, arg) in argv.enumerate() {
            stack.write_word(index + 1, stack.pointer() + offset as u64);
            let end = offset + arg.len();
            stack.bytes[offset..end].copy_from_slice(arg);
            offset = end + 1;
        }
        Some(stack)
    }

    fn write_word(&mut self, index: usize, value: u64) {
        let start = index * WORD_BYTES;
        self.bytes[start..start + WORD_BYTES].copy_from_slice(&value.to_le_bytes());
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    pub fn offset(&self) -> usize {
        FRAME_SIZE as usize - self.length
    }

    pub fn pointer(&self) -> u64 {
        STACK_TOP - self.length as u64
    }

    pub fn argv(&self) -> u64 {
        self.pointer() + WORD_BYTES as u64
    }
}

pub fn source_offset(address: u64, length: usize) -> Option<usize> {
    if length > MAX_ARGUMENT_BYTES {
        return None;
    }
    if length == 0 {
        return Some(0);
    }
    let end = address.checked_add(length as u64)?;
    (address >= STACK_BASE && end <= STACK_TOP).then(|| (address - STACK_BASE) as usize)
}
