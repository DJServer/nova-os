use nova_abi::{
    keyboard::NavigationKey,
    terminal::{Input, Transcript},
    vfs::AbsolutePath,
};

#[test]
fn input_edits_at_the_caret_and_keeps_the_suffix() {
    let mut input = Input::default();
    for &byte in b"echo axcd" {
        assert!(input.key(byte));
    }
    assert!(input.navigate(NavigationKey::Left));
    assert!(input.navigate(NavigationKey::Left));
    assert!(input.key(8));
    assert!(input.key(b'b'));
    assert_eq!(input.text(), b"echo abcd");
    assert_eq!(input.caret(), 7);
    assert!(input.navigate(NavigationKey::Home));
    assert!(input.navigate(NavigationKey::Delete));
    assert!(input.key(b'e'));
    assert!(input.navigate(NavigationKey::End));
    assert_eq!(input.text(), b"echo abcd");
    assert_eq!(input.caret(), input.text().len());
    assert!(!input.key(b'\n'));
}

#[test]
fn transcript_reflows_wrapped_lines_and_normalizes_file_bytes() {
    let mut storage = [0; 64];
    let mut output = Transcript::new(&mut storage);
    output.write(b"abcdefgh\r\n\nA\t\xffB\n");
    let rows = |width| {
        output
            .rows(width)
            .map(|row| row.text().to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(4),
        [
            b"abcd".to_vec(),
            b"efgh".to_vec(),
            b"".to_vec(),
            b"A   ".to_vec(),
            b" ?B".to_vec()
        ]
    );
    assert_eq!(
        rows(20),
        [b"abcdefgh".to_vec(), b"".to_vec(), b"A    ?B".to_vec()]
    );
    output.clear();
    assert_eq!(output.rows(20).count(), 0);
}

#[test]
fn transcript_evicts_the_oldest_bytes_when_full() {
    let mut storage = [0; 8];
    let mut output = Transcript::new(&mut storage);
    output.write(b"discard\nnew\nlast");
    assert_eq!(
        output
            .rows(8)
            .map(|row| row.text().to_vec())
            .collect::<Vec<_>>(),
        [b"new".to_vec(), b"last".to_vec()]
    );
}

#[test]
fn terminal_paths_resolve_relative_names_without_leaving_the_root() {
    let root = AbsolutePath::default();
    assert_eq!(root.resolve("../../boot//.").unwrap().text(), "/boot");
    let data = root.resolve("data/notes").unwrap();
    assert_eq!(data.resolve("../foo.txt").unwrap().text(), "/data/foo.txt");
    assert_eq!(
        data.resolve("/boot/hello.elf").unwrap().text(),
        "/boot/hello.elf"
    );
    assert!(data.resolve("invalid?").is_none());
    assert!(data.resolve(&"subfolder/".repeat(16)).is_none());
}
