use nova_abi::boot_options::BootOptions;

#[test]
fn the_desktop_word_selects_a_desktop_boot() {
    assert!(BootOptions::parse(b"desktop").desktop);
    assert!(BootOptions::parse(b"quiet\tdesktop other").desktop);
}

#[test]
fn other_lines_keep_the_console_prompt() {
    for line in [
        &b""[..],
        b"desktops",
        b"no-desktop",
        b"desk top",
        b"DESKTOP",
    ] {
        assert_eq!(BootOptions::parse(line), BootOptions::default(), "{line:?}");
    }
}
