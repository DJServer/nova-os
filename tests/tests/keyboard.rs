use nova_abi::keyboard::{Key, Keyboard, NavigationKey};

#[test]
fn types_lowercase_and_edits_commands() {
    let mut keyboard = Keyboard::default();
    let bytes: Vec<_> = [0x23, 0xa3, 0x12, 0x26, 0x19, 0x0e, 0x19, 0x1c]
        .into_iter()
        .filter_map(|scan| keyboard.decode(scan))
        .collect();
    assert_eq!(bytes, b"help\x08p\r".map(Key::Byte));
}

#[test]
fn decodes_shift_caps_and_extended_sequences() {
    let mut keyboard = Keyboard::default();
    let bytes: Vec<_> = [
        0x2a, 0x1e, 0x02, 0xaa, 0x1e, 0x3a, 0x3a, 0x1e, 0x36, 0x1e, 0xb6, 0xba, 0xe0, 0x48, 0xe0,
        0x1c, 0xe0, 0x53, 0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0xc5, 0x39,
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        bytes,
        [
            Key::Byte(b'A'),
            Key::Byte(b'!'),
            Key::Byte(b'a'),
            Key::Byte(b'A'),
            Key::Byte(b'a'),
            Key::Navigation(NavigationKey::Up),
            Key::Byte(b'\r'),
            Key::Navigation(NavigationKey::Delete),
            Key::Byte(b' ')
        ]
    );
}

#[test]
fn reports_navigation_without_emitting_text_or_key_releases() {
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [
        0x49, // Numeric keypad, without the extended prefix.
        0xe0, 0x49, 0xe0, 0xc9, 0xe0, 0x51, 0xe0, 0xd1, 0xe0, 0x4f, 0xe0, 0xcf, 0x01, 0x81, 0x1e,
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        keys,
        [
            Key::PageUp,
            Key::PageDown,
            Key::Navigation(NavigationKey::End),
            Key::Escape,
            Key::Byte(b'a')
        ]
    );
}

#[test]
fn desktop_navigation_requires_an_extended_make_code() {
    use NavigationKey::*;

    let mut keyboard = Keyboard::default();
    for (scan, key) in [
        (0x4b, Left),
        (0x4d, Right),
        (0x48, Up),
        (0x50, Down),
        (0x47, Home),
        (0x4f, End),
        (0x53, Delete),
    ] {
        assert_eq!(keyboard.decode(scan), None);
        assert_eq!(keyboard.decode(0xe0), None);
        assert_eq!(keyboard.decode(scan), Some(Key::Navigation(key)));
        assert_eq!(keyboard.decode(0xe0), None);
        assert_eq!(keyboard.decode(scan | 0x80), None);
    }
}

#[test]
fn f10_reports_one_menu_key_per_press() {
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [0x44, 0x44, 0xc4, 0xe0, 0x44, 0x1e, 0x44, 0xc4]
        .into_iter()
        .filter_map(|scan| keyboard.decode(scan))
        .collect();
    assert_eq!(
        keys,
        [
            Key::Navigation(NavigationKey::Menu),
            Key::Byte(b'a'),
            Key::Navigation(NavigationKey::Menu)
        ]
    );
}

#[test]
fn alt_window_shortcuts_track_both_modifiers_and_ignore_key_repeat() {
    use NavigationKey::{CloseWindow, NextWindow, PreviousWindow};
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [
        0x0f, 0x8f, 0x3e, 0xbe, // Plain Tab types a tab; F4 gives nothing.
        0x38, 0x0f, 0x0f, 0x8f, // Left Alt, Tab, repeat, release.
        0x2a, 0x0f, 0x8f, 0xaa, // Shift reverses Tab.
        0x3e, 0x3e, 0xbe, // F4 and repeat.
        0xe0, 0x38, 0xb8, 0x0f, 0x8f, // Right Alt remains held after left Alt releases.
        0xe0, 0xb8, 0x1e, // Releasing both restores ordinary input.
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        keys,
        [
            Key::Byte(b'\t'),
            Key::Navigation(NextWindow),
            Key::Navigation(PreviousWindow),
            Key::Navigation(CloseWindow),
            Key::Navigation(NextWindow),
            Key::Byte(b'a'),
        ]
    );
}

#[test]
fn alt_space_opens_the_window_menu_and_plain_space_still_repeats() {
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [0x38, 0x39, 0x39, 0xb9, 0xb8, 0x39, 0x39, 0xb9]
        .into_iter()
        .filter_map(|scan| keyboard.decode(scan))
        .collect();
    assert_eq!(
        keys,
        [
            Key::Navigation(NavigationKey::WindowMenu),
            Key::Byte(b' '),
            Key::Byte(b' ')
        ]
    );
}

#[test]
fn control_letters_give_control_bytes_and_tab_types_a_tab() {
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [
        0x1d, 0x2e, // Left Ctrl+C.
        0x20, 0x02, // Ctrl+D, Ctrl with a digit gives nothing.
        0x9d, 0x2e, // Released: c.
        0xe0, 0x1d, 0x26, 0xe0, 0x9d, // Right Ctrl+L.
        0x0f, 0x8f, // Tab.
        0x38, 0x0f, 0x8f, 0xb8, // Alt+Tab stays a window switch.
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        keys,
        [
            Key::Byte(3),
            Key::Byte(4),
            Key::Byte(b'c'),
            Key::Byte(12),
            Key::Byte(b'\t'),
            Key::Navigation(NavigationKey::NextWindow),
        ]
    );
}

#[test]
fn alt_shift_switches_to_the_russian_layout_and_back() {
    use nova_abi::text::cell;
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [
        0x38, 0x2a, 0xaa, 0xb8, // Alt+Shift: Russian.
        0x23, 0x2a, 0x13, 0xaa, 0x29, 0x35, // р, Shift+к, ё, period.
        0x1d, 0x2e, 0x9d, // Ctrl+C still gives its control byte.
        0x3a, 0xba, 0x1e, 0x3a, 0xba, // Caps Lock gives Ф.
        0x38, 0x2a, 0x0f, 0x8f, 0xaa, 0xb8, // Alt+Shift+Tab keeps the layout.
        0x2a, 0x38, 0xb8, 0xaa, // Shift+Alt: Latin.
        0x23,
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        keys,
        [
            Key::Navigation(NavigationKey::LayoutCyrillic),
            Key::Byte(cell('р').unwrap()),
            Key::Byte(cell('К').unwrap()),
            Key::Byte(cell('ё').unwrap()),
            Key::Byte(b'.'),
            Key::Byte(3),
            Key::Byte(cell('Ф').unwrap()),
            Key::Navigation(NavigationKey::PreviousWindow),
            Key::Navigation(NavigationKey::LayoutLatin),
            Key::Byte(b'h'),
        ]
    );
    assert!(!keyboard.is_cyrillic());
}

#[test]
fn shift_with_caret_keys_selects_and_clipboard_keys_have_their_own_codes() {
    use NavigationKey::*;
    let mut keyboard = Keyboard::default();
    let keys: Vec<_> = [
        // Shift+Left, Shift+End, then Left without Shift.
        0x2a, 0xe0, 0x4b, 0xe0, 0x4f, 0xaa, 0xe0, 0x4b,
        // Ctrl+Shift+C, Ctrl+Shift+V, Ctrl+Shift+X, then Ctrl+C.
        0x1d, 0x2a, 0x2e, 0x2f, 0x2d, 0xaa, 0x2e,
        // Ctrl+Insert, then Shift+Insert and Shift+Delete.
        0xe0, 0x52, 0x9d, 0x2a, 0xe0, 0x52, 0xe0, 0x53, 0xaa,
        // Ctrl+Shift+Z redoes; Ctrl+Z and Ctrl+Y stay control bytes.
        0x1d, 0x2a, 0x2c, 0xaa, 0x2c, 0x15, 0x9d,
    ]
    .into_iter()
    .filter_map(|scan| keyboard.decode(scan))
    .collect();
    assert_eq!(
        keys,
        [
            Key::Navigation(SelectLeft),
            Key::Navigation(SelectEnd),
            Key::Navigation(Left),
            Key::Navigation(Copy),
            Key::Navigation(Paste),
            Key::Navigation(Cut),
            Key::Byte(3),
            Key::Navigation(Copy),
            Key::Navigation(Paste),
            Key::Navigation(Cut),
            Key::Navigation(Redo),
            Key::Byte(26),
            Key::Byte(25),
        ]
    );
}

#[test]
fn selecting_keys_round_trip_and_name_their_plain_move() {
    use NavigationKey::*;
    for code in 17..=25 {
        let key = NavigationKey::decode(code).unwrap();
        assert_eq!(key as u8, code);
        assert!(!key.compositor_only());
    }
    assert_eq!(NavigationKey::decode(27), None);
    for (select, plain) in [
        (SelectLeft, Left),
        (SelectRight, Right),
        (SelectUp, Up),
        (SelectDown, Down),
        (SelectHome, Home),
        (SelectEnd, End),
    ] {
        assert!(select.selects());
        assert_eq!(select.plain(), plain);
        assert!(!plain.selects());
    }
    assert!(!Copy.selects());
    assert_eq!(Paste.plain(), Paste);
}
