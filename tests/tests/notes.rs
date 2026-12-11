use nova_abi::{
    keyboard::NavigationKey,
    notes::{COLUMNS, LINES, Notes},
};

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
    for byte in [0u8, 9, 27, 0x80, 0xbf] {
        assert!(!notes.key(byte));
    }
    assert_eq!(notes, typed(b"a"));
    // Russian letters are cells too (docs/adr/gui-cyrillic.md).
    assert!(notes.key(0xff));
}

#[test]
fn moving_the_caret_allows_insertion_and_backspace_inside_a_line() {
    let mut notes = typed(b"hi\rok");
    assert_eq!(notes.caret(), (1, 2));
    let end = notes.clone();
    assert!(notes.place_caret(1, 1));
    assert_ne!(notes, end);
    assert!(notes.key(b'x'));
    assert_eq!(notes.line(1), b"oxk");
    assert_eq!(notes.caret(), (1, 2));
    assert!(notes.key(8));
    assert_eq!(notes.line(1), b"ok");
    assert_eq!(notes.caret(), (1, 1));
    assert!(notes.place_caret(0, 0));
    assert!(notes.key(b'a'));
    assert_eq!(notes.line(0), b"ahi");
}

#[test]
fn caret_clamps_to_the_line_and_preserves_fixed_row_boundaries() {
    let mut notes = typed(b"first\nlast");
    assert!(!notes.place_caret(1, usize::MAX));
    assert!(!notes.place_caret(LINES, 0));
    assert_eq!(notes.caret(), (1, 4));
    assert!(notes.place_caret(1, 0));
    assert!(!notes.key(8));
    assert_eq!(notes.line(1), b"last");
    assert!(notes.place_caret(0, 2));
    assert!(notes.key(b'\r'));
    assert_eq!(notes.caret(), (1, 4));
}

#[test]
fn a_full_line_allows_deletion_and_replacement_at_the_caret() {
    let mut notes = typed(&[b'a'; COLUMNS]);
    assert!(notes.place_caret(0, 5));
    assert!(!notes.key(b'z'));
    assert!(notes.key(8));
    assert!(notes.key(b'z'));
    assert_eq!(notes.line(0), b"aaaazaaaaaaaaaa");
    assert_eq!(notes.caret(), (0, 5));
}

#[test]
fn arrows_and_row_edges_move_the_caret_across_bounded_rows() {
    use NavigationKey::*;

    let mut notes = typed(b"abc\rd");
    assert!(notes.navigation_key(Up));
    assert_eq!(notes.caret(), (0, 1));
    assert!(!notes.navigation_key(Up));
    assert!(notes.navigation_key(End));
    assert_eq!(notes.caret(), (0, 3));
    assert!(notes.navigation_key(Down));
    assert_eq!(notes.caret(), (1, 1));
    assert!(!notes.navigation_key(Right));
    assert!(notes.navigation_key(Home));
    assert_eq!(notes.caret(), (1, 0));
    assert!(notes.navigation_key(Left));
    assert_eq!(notes.caret(), (0, 3));
    assert!(notes.navigation_key(Right));
    assert_eq!(notes.caret(), (1, 0));
    assert!(!notes.navigation_key(Down));
}

#[test]
fn forward_delete_erases_at_the_caret_without_moving_it() {
    let mut notes = typed(b"abc\rde");
    assert!(notes.place_caret(0, 1));
    assert!(notes.navigation_key(NavigationKey::Delete));
    assert_eq!(notes.line(0), b"ac");
    assert_eq!(notes.caret(), (0, 1));
    assert!(notes.key(8));
    assert_eq!(notes.line(0), b"c");
    assert_eq!(notes.caret(), (0, 0));
    assert!(notes.navigation_key(NavigationKey::End));
    assert!(!notes.navigation_key(NavigationKey::Delete));
    assert_eq!(notes.line(1), b"de");
}

#[test]
fn a_narrow_view_wraps_text_and_keeps_caret_and_hits_in_the_same_note() {
    use nova_abi::notes::{Notes, View};

    let mut note = Notes::new();
    for &key in b"abcdefghi" {
        note.key(key);
    }
    let wide = View::new(&note, 150, 60);
    assert_eq!(
        wide.rows().collect::<Vec<_>>(),
        [(16, b"abcdefghi".as_slice()), (26, b"")]
    );
    assert_eq!(wide.caret(), Some((57, 16)));

    let narrow = View::new(&note, 30, 60);
    assert_eq!(
        narrow.rows().collect::<Vec<_>>(),
        [
            (16, b"abcd".as_slice()),
            (26, b"efgh"),
            (36, b"i"),
            (46, b"")
        ]
    );
    assert_eq!(narrow.caret(), Some((9, 36)));
    assert_eq!(narrow.hit(10, 26), Some((0, 5, 26)));
    assert_eq!(narrow.hit(10, 24), None);
    let (line, column, _) = narrow.hit(10, 26).unwrap();
    note.place_caret(line, column);
    note.key(b'X');
    assert_eq!(note.line(0), b"abcdeXfghi");
    assert_eq!(View::new(&note, 30, 28).caret(), Some((15, 16)));
    assert_eq!(View::new(&note, 150, 60).caret(), Some((39, 16)));
    assert_eq!(View::new(&note, 30, 12).caret(), None);
}
