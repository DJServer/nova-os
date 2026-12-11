use nova_abi::{
    keyboard::NavigationKey,
    text_editor::{LoadReport, TextEditor},
};

fn rows(editor: &TextEditor<'_>) -> Vec<String> {
    editor
        .visible_rows()
        .map(|row| String::from_utf8(row.to_vec()).unwrap())
        .collect()
}

fn type_text(editor: &mut TextEditor<'_>, text: &str) {
    for byte in text.bytes() {
        assert!(editor.key(byte), "{byte:?}");
    }
}

#[test]
fn loading_normalizes_line_endings_tabs_and_unsupported_bytes() {
    let mut buffer = [0; 64];
    let mut editor = TextEditor::new(&mut buffer);
    let report = editor.load(b"one\r\ntwo\rthree\tx\xff\n");
    assert_eq!(editor.text(), b"one\ntwo\nthree    x?\n");
    assert_eq!(
        report,
        LoadReport {
            truncated: false,
            converted: true
        }
    );
    assert_eq!(editor.lines(), 4);
    assert_eq!(editor.caret(), (0, 0));
    assert!(!editor.is_modified());

    let report = editor.load(b"plain\n");
    assert_eq!(report, LoadReport::default());

    let mut small = [0; 4];
    let mut editor = TextEditor::new(&mut small);
    assert!(editor.load(b"abcdef").truncated);
    assert_eq!(editor.text(), b"abcd");
}

#[test]
fn typing_inserts_at_the_caret_and_respects_capacity() {
    let mut buffer = [0; 12];
    let mut editor = TextEditor::new(&mut buffer);
    editor.set_viewport(5, 20);
    type_text(&mut editor, "helo");
    editor.navigation_key(NavigationKey::Left);
    type_text(&mut editor, "l");
    assert_eq!(editor.text(), b"hello");
    assert!(editor.is_modified());
    editor.navigation_key(NavigationKey::End);
    type_text(&mut editor, "\rworld");
    assert_eq!(editor.text(), b"hello\nworld");
    assert_eq!(editor.caret(), (1, 5));
    // One byte of room is left; a tab at column 5 needs three spaces.
    assert!(!editor.key(b'\t'));
    assert!(editor.key(b'!'));
    assert!(!editor.key(b'?'));
    assert_eq!(editor.text(), b"hello\nworld!");
    editor.mark_saved();
    assert!(!editor.is_modified());
    // Control bytes other than editing keys are ignored.
    assert!(!editor.key(0x13));
}

#[test]
fn backspace_and_delete_join_lines() {
    let mut buffer = [0; 32];
    let mut editor = TextEditor::new(&mut buffer);
    editor.load(b"ab\ncd");
    editor.set_viewport(5, 20);
    editor.navigation_key(NavigationKey::Down);
    assert_eq!(editor.caret(), (1, 0));
    assert!(editor.key(8));
    assert_eq!(editor.text(), b"abcd");
    assert_eq!(editor.caret(), (0, 2));
    assert!(editor.navigation_key(NavigationKey::Delete));
    assert_eq!(editor.text(), b"abd");
    editor.navigation_key(NavigationKey::Home);
    assert!(!editor.key(8), "backspace at the start changes nothing");
    editor.navigation_key(NavigationKey::End);
    assert!(!editor.navigation_key(NavigationKey::Delete));
}

#[test]
fn vertical_moves_keep_the_goal_column_and_stop_at_the_edges() {
    let mut buffer = [0; 64];
    let mut editor = TextEditor::new(&mut buffer);
    editor.load(b"long line\nab\nanother line");
    editor.set_viewport(10, 40);
    editor.navigation_key(NavigationKey::End);
    assert_eq!(editor.caret(), (0, 9));
    editor.navigation_key(NavigationKey::Down);
    assert_eq!(editor.caret(), (1, 2));
    editor.navigation_key(NavigationKey::Down);
    assert_eq!(
        editor.caret(),
        (2, 9),
        "the goal column survives a short line"
    );
    editor.navigation_key(NavigationKey::Down);
    assert_eq!(
        editor.caret(),
        (2, 12),
        "Down on the last line goes to its end"
    );
    editor.navigation_key(NavigationKey::Up);
    editor.navigation_key(NavigationKey::Up);
    editor.navigation_key(NavigationKey::Up);
    assert_eq!(
        editor.caret(),
        (0, 0),
        "Up on the first line goes to its start"
    );
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    editor.navigation_key(NavigationKey::Right);
    assert_eq!(editor.caret(), (1, 0), "Right crosses the line end");
    editor.navigation_key(NavigationKey::Left);
    assert_eq!(editor.caret(), (0, 9));
}

#[test]
fn the_viewport_scrolls_to_keep_the_caret_visible() {
    let text: String = (0..20)
        .map(|line| format!("line {line:02} text\n"))
        .collect();
    let mut buffer = vec![0; 1024];
    let mut editor = TextEditor::new(&mut buffer);
    editor.load(text.as_bytes());
    editor.set_viewport(5, 8);
    assert_eq!(
        rows(&editor),
        ["line 00 ", "line 01 ", "line 02 ", "line 03 ", "line 04 "]
    );
    for _ in 0..7 {
        editor.navigation_key(NavigationKey::Down);
    }
    assert_eq!(editor.caret(), (7, 0));
    assert_eq!(editor.scroll(), (3, 0));
    assert_eq!(editor.caret_in_view(), Some((4, 0)));
    editor.navigation_key(NavigationKey::End);
    assert_eq!(editor.scroll(), (3, 5), "the view follows the caret right");
    assert_eq!(rows(&editor)[4], "07 text");
    editor.navigation_key(NavigationKey::Home);
    assert_eq!(editor.scroll(), (3, 0));

    assert!(editor.page(true));
    assert_eq!(editor.caret().0, 11);
    assert!(editor.caret_in_view().is_some());
    assert!(editor.page(false));
    assert_eq!(editor.caret().0, 7);
    assert!(editor.caret_in_view().is_some());
}

#[test]
fn a_click_places_the_caret_within_existing_text() {
    let mut buffer = [0; 64];
    let mut editor = TextEditor::new(&mut buffer);
    editor.load(b"first\nsecond\n");
    editor.set_viewport(10, 40);
    assert!(editor.place(1, 3));
    assert_eq!(editor.caret(), (1, 3));
    editor.place(1, 30);
    assert_eq!(editor.caret(), (1, 6), "past the end lands on the line end");
    editor.place(9, 2);
    assert_eq!(
        editor.caret(),
        (2, 0),
        "below the text lands on the last line"
    );
    type_text(&mut editor, "x");
    assert_eq!(editor.text(), b"first\nsecond\nx");
}

#[test]
fn russian_text_loads_from_utf8_and_types_as_cells() {
    let mut buffer = [0; 64];
    let mut editor = TextEditor::new(&mut buffer);
    let report = editor.load("Привет\nмир".as_bytes());
    assert!(!report.converted);
    let mut bytes = [0; 128];
    let length = nova_abi::text::encode_all(editor.text(), &mut bytes);
    assert_eq!(&bytes[..length], "Привет\nмир".as_bytes());
    assert!(editor.key(nova_abi::text::cell('ё').unwrap()));
    let report = editor.load("a€?".as_bytes());
    assert!(report.converted);
    assert_eq!(editor.text(), b"a??");
    assert!(!editor.load(b"what?").converted);
}
