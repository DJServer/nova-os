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

#[test]
fn a_hardware_entry_selects_fixed_work_and_a_cpu_count() {
    let options = BootOptions::parse(b"fixed-work cpus=4");
    assert!(options.fixed_work && !options.desktop);
    assert_eq!(options.cpus, Some(4));
    assert_eq!(BootOptions::parse(b"fixed-work").cpus, None);
    for line in [&b"cpus=0"[..], b"cpus=", b"cpus=-1", b"cpus=x", b"cpu=2"] {
        assert_eq!(BootOptions::parse(line), BootOptions::default(), "{line:?}");
    }
}
