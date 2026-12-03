use nova_abi::{
    args::{Arguments, InitialStack, MAX_ARGUMENT_BYTES, source_offset},
    user::{STACK_BASE, STACK_TOP},
};

fn word(bytes: &[u8], index: usize) -> u64 {
    let start = index * size_of::<u64>();
    u64::from_le_bytes(bytes[start..start + size_of::<u64>()].try_into().unwrap())
}

#[test]
fn builds_an_aligned_child_stack_with_copied_strings() {
    let stack = InitialStack::build("hello.elf", b"  alpha   beta ").unwrap();
    assert!(stack.pointer().is_multiple_of(16));
    assert!(stack.pointer() >= STACK_BASE);
    assert_eq!(stack.pointer() + stack.bytes().len() as u64, STACK_TOP);
    assert_eq!(stack.argv(), stack.pointer() + 8);
    assert_eq!(word(stack.bytes(), 0), 3);
    for (index, expected) in [b"hello.elf\0".as_slice(), b"alpha\0", b"beta\0"]
        .iter()
        .enumerate()
    {
        let offset = (word(stack.bytes(), index + 1) - stack.pointer()) as usize;
        assert!(stack.bytes()[offset..].starts_with(expected));
    }
    assert_eq!(word(stack.bytes(), 4), 0);
}

#[test]
fn bounds_the_argument_count_and_validates_the_caller_range() {
    assert!(InitialStack::build("hello.elf", b"a b c d e f g h").is_some());
    assert!(InitialStack::build("hello.elf", b"a b c d e f g h i").is_none());
    assert!(InitialStack::build("hello.elf", &[b'a'; MAX_ARGUMENT_BYTES]).is_some());
    assert!(InitialStack::build("hello.elf", &[b'a'; MAX_ARGUMENT_BYTES + 1]).is_none());
    assert!(InitialStack::build("hello.elf", b"a\0b").is_none());
    assert_eq!(
        word(InitialStack::build("hello.elf", b"").unwrap().bytes(), 0),
        1
    );

    assert_eq!(source_offset(STACK_BASE, MAX_ARGUMENT_BYTES), Some(0));
    assert_eq!(source_offset(STACK_TOP - 1, 1), Some(4095));
    assert_eq!(source_offset(STACK_BASE - 1, 1), None);
    assert_eq!(source_offset(STACK_TOP - 1, 2), None);
    assert_eq!(source_offset(u64::MAX, 2), None);
}

#[test]
fn decodes_owned_stack_strings_and_rejects_bad_metadata() {
    let stack = InitialStack::build("echo.elf", b"red green").unwrap();
    let args = Arguments::parse(stack.pointer(), stack.bytes()).unwrap();
    assert_eq!(args.program_name(), Some("echo.elf"));
    assert_eq!(args.arguments(), ["red", "green"]);
    assert!(Arguments::empty().arguments().is_empty());
    assert_eq!(Arguments::empty().program_name(), None);
    assert!(Arguments::parse(stack.pointer() + 1, stack.bytes()).is_none());

    for (index, value) in [
        (0, 0),
        (0, u64::MAX),
        (1, stack.pointer()),
        (2, STACK_TOP),
        (4, 1),
    ] {
        let mut malformed = stack.bytes().to_vec();
        malformed[index * 8..(index + 1) * 8].copy_from_slice(&value.to_le_bytes());
        assert!(Arguments::parse(stack.pointer(), &malformed).is_none());
    }

    let mut malformed = stack.bytes().to_vec();
    let last_word = (word(&malformed, 3) - stack.pointer()) as usize;
    malformed[last_word..].fill(b'x');
    assert!(Arguments::parse(stack.pointer(), &malformed).is_none());
}
