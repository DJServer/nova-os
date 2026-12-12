use nova_abi::{
    keyboard::NavigationKey,
    terminal::{History, Input, Transcript, common_prefix},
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

#[test]
fn control_edits_cut_words_and_line_ends() {
    let mut input = Input::default();
    input.set(b"cat /data/a  ");
    assert!(input.delete_word());
    assert_eq!(input.text(), b"cat ");
    input.set(b"echo one two");
    input.place_caret(8);
    assert_eq!(input.word_at_caret(), (5, &b"one"[..]));
    assert!(input.delete_to_end());
    assert_eq!(input.text(), b"echo one");
    assert!(input.delete_to_start());
    assert_eq!(input.text(), b"");
    assert!(!input.delete_word());
    input.set(b"a\x01b");
    assert_eq!(input.text(), b"ab");
    assert!(input.insert(b"cd"));
    assert_eq!(input.text(), b"abcd");
    assert_eq!(common_prefix(b"notes", b"nova"), 2);
}

#[test]
fn history_walks_back_and_restores_the_edited_line() {
    let mut history = History::default();
    let mut input = Input::default();
    assert!(!history.older(&mut input));
    for line in [&b"ls"[..], b"  ", b"cat a", b"cat a", b"pwd"] {
        let _ = history.push(line);
    }
    assert_eq!(history.len(), 3);
    input.set(b"ec");
    assert!(history.older(&mut input));
    assert_eq!(input.text(), b"pwd");
    assert!(history.older(&mut input));
    assert!(history.older(&mut input));
    assert_eq!(input.text(), b"ls");
    assert!(!history.older(&mut input));
    assert!(history.newer(&mut input));
    assert_eq!(input.text(), b"cat a");
    assert!(history.newer(&mut input));
    assert!(history.newer(&mut input));
    assert_eq!(input.text(), b"ec");
    assert!(!history.newer(&mut input));
}

#[test]
fn history_drops_the_oldest_lines_when_full() {
    let mut history = History::default();
    let line = [b'x'; 100];
    for index in 0..30_u8 {
        let mut entry = line;
        entry[0] = b'a' + index % 26;
        entry[1] = b'0' + index / 26;
        let _ = history.push(&entry);
    }
    assert_eq!(history.len(), 20);
    let first = history.entries().next().unwrap();
    assert_eq!(&first[..2], b"k0");
}

#[test]
fn history_saves_as_lines_and_restores_into_a_new_session() {
    let mut history = History::default();
    assert!(history.push(b"ls"));
    assert!(!history.push(b"ls"), "a repeat is not recorded");
    assert!(history.push(b"echo \xef\xf0"));
    assert_eq!(history.bytes(), b"ls\necho \xef\xf0\n");
    let mut next = History::default();
    next.restore(history.bytes());
    let mut input = Input::default();
    assert!(next.older(&mut input));
    assert_eq!(input.text(), b"echo \xef\xf0");
    assert!(next.older(&mut input));
    assert_eq!(input.text(), b"ls");
    next.restore(&[]);
    assert!(next.is_empty());
    assert_eq!(next.bytes(), b"");
}

#[test]
fn the_transcript_decodes_utf8_and_keeps_typed_cells() {
    let mut bytes = [0; 64];
    let mut transcript = Transcript::new(&mut bytes);
    let word = "мир".as_bytes();
    transcript.write(&word[..3]);
    transcript.write(&word[3..]);
    transcript.write(b"\n");
    let typed = [nova_abi::text::cell('Я').unwrap(), b'!'];
    transcript.write_cells(&typed);
    let rows: Vec<Vec<u8>> = transcript.rows(20).map(|row| row.text().to_vec()).collect();
    let mut expected = Vec::new();
    nova_abi::text::decode_all("мир".as_bytes(), |cell| expected.push(cell));
    assert_eq!(rows, [expected, typed.to_vec()]);
    let mut input = Input::default();
    assert!(input.key(typed[0]));
    assert_eq!(input.text(), &typed[..1]);
}

#[test]
fn transcript_rows_tell_a_wrapped_line_from_an_ended_one() {
    let mut bytes = [0; 64];
    let mut transcript = nova_abi::terminal::Transcript::new(&mut bytes);
    transcript.write(b"abcdefg\nhi\n");
    let rows: Vec<_> = transcript
        .rows(4)
        .map(|row| (row.text().to_vec(), row.continues()))
        .collect();
    assert_eq!(
        rows,
        [
            (b"abcd".to_vec(), true),
            (b"efg".to_vec(), false),
            (b"hi".to_vec(), false),
        ]
    );
}
