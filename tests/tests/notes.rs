use nova_abi::notes::{COLUMNS, LINES, Notes};

fn typed(keys: &[u8]) -> Notes {
    let mut notes = Notes::new();
    for &key in keys {
        notes.key(key);
    }
    notes
}

#[test]
fn printable_keys_fill_the_current_line() {
    let notes = typed(b"hi there");
    assert_eq!(notes.line(0), b"hi there");
    assert_eq!(notes.line(1), b"");
    assert_eq!(notes.current(), 0);
}

#[test]
fn a_full_line_ignores_more_characters() {
    let mut notes = typed(&[b'a'; COLUMNS]);
    assert!(!notes.key(b'b'));
    assert_eq!(notes.line(0), &[b'a'; COLUMNS]);
}

#[test]
fn enter_moves_to_the_next_line_until_the_last() {
    let mut notes = typed(b"hi\rok");
    assert_eq!(notes.line(0), b"hi");
    assert_eq!(notes.line(1), b"ok");
    assert_eq!(notes.current(), LINES - 1);
    assert!(!notes.key(b'\r'));
    assert!(!notes.key(b'\n'));
    assert_eq!(notes.current(), LINES - 1);
}

#[test]
fn backspace_deletes_and_joins_back_to_the_previous_line() {
    let mut notes = typed(b"hi\nok");
    assert!(notes.key(8));
    assert!(notes.key(0x7f));
    assert_eq!(notes.line(1), b"");
    assert_eq!(notes.current(), 1);
    assert!(notes.key(8));
    assert_eq!(notes.current(), 0);
    assert!(notes.key(b'!'));
    assert_eq!(notes.line(0), b"hi!");
    assert!(notes.key(8) && notes.key(8) && notes.key(8));
    assert!(!notes.key(8));
    assert_eq!(notes, Notes::new());
}

#[test]
fn other_bytes_change_nothing() {
    let mut notes = typed(b"a");
    for byte in [0u8, 9, 27, 0x80, 0xff] {
        assert!(!notes.key(byte));
    }
    assert_eq!(notes, typed(b"a"));
}
