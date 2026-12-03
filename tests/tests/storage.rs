use nova_abi::storage::files::{Directory, FileError, MAX_FILE_TEXT, MAX_FILES, latest_directory};
use nova_abi::storage::{MAX_TEXT, SECTOR_BYTES, encode, latest};

#[test]
fn selects_newest_valid_record_and_falls_back_after_corruption() {
    let mut sectors = [
        encode(4, b"older note").unwrap(),
        encode(5, b"latest note").unwrap(),
    ];
    let (index, record) = latest(&sectors).unwrap().unwrap();
    assert_eq!(
        (index, record.generation, record.text),
        (1, 5, b"latest note".as_slice())
    );
    sectors[1][20] ^= 1;
    let (index, record) = latest(&sectors).unwrap().unwrap();
    assert_eq!(
        (index, record.generation, record.text),
        (0, 4, b"older note".as_slice())
    );
    sectors[0][SECTOR_BYTES - 1] ^= 1;
    assert!(latest(&sectors).is_err());
}

#[test]
fn distinguishes_blank_media_from_invalid_records() {
    assert_eq!(latest(&[[0; SECTOR_BYTES]; 2]).unwrap(), None);
    assert!(encode(0, b"missing generation").is_err());
    assert!(encode(1, b"").is_err());
    assert!(encode(1, b"contains\nnewline").is_err());
    assert!(encode(1, &[b'a'; MAX_TEXT + 1]).is_err());
    let valid = encode(1, &[b'a'; MAX_TEXT]).unwrap();
    assert_eq!(
        latest(&[valid, [0; SECTOR_BYTES]])
            .unwrap()
            .unwrap()
            .1
            .text
            .len(),
        MAX_TEXT
    );
}

#[test]
fn directory_round_trips_overwrite_removal_and_recovery() {
    let mut directory = Directory::new();
    directory.write("alpha.txt", b"first version").unwrap();
    directory.write("beta.txt", b"keep this").unwrap();
    let original = directory.encode(1).unwrap();
    directory.write("alpha.txt", b"updated value").unwrap();
    directory.remove("beta.txt").unwrap();
    let mut copies = [original, directory.encode(2).unwrap()];
    let (slot, generation, newest) = latest_directory(&copies).unwrap().unwrap();
    assert_eq!((slot, generation, newest.count()), (1, 2, 1));
    assert_eq!(newest.find("alpha.txt").unwrap().text(), b"updated value");
    assert!(newest.find("beta.txt").is_none());
    copies[1][50] ^= 1;
    let (slot, generation, recovered) = latest_directory(&copies).unwrap().unwrap();
    assert_eq!((slot, generation, recovered.count()), (0, 1, 2));
    assert_eq!(
        recovered.find("alpha.txt").unwrap().text(),
        b"first version"
    );
    assert_eq!(recovered.file(1).unwrap().name(), "beta.txt");
    assert!(latest_directory(&[[0; SECTOR_BYTES]; 2]).unwrap().is_none());
}

#[test]
fn directory_bounds_names_and_frees_a_slot_on_removal() {
    let mut directory = Directory::new();
    assert_eq!(
        directory.write("../name", b"text"),
        Err(FileError::InvalidName)
    );
    assert_eq!(directory.write("name", b""), Err(FileError::InvalidText));
    for index in 0..MAX_FILES {
        directory.write(&format!("file{index}"), b"test").unwrap();
    }
    assert_eq!(directory.write("overflow", b"text"), Err(FileError::Full));
    directory.write("file0", b"update while full").unwrap();
    assert_eq!(directory.count(), MAX_FILES);
    assert_eq!(directory.remove("missing"), Err(FileError::Missing));
    directory.remove("file1").unwrap();
    directory.write("new", b"new file").unwrap();
    assert_eq!(directory.file(1).unwrap().name(), "file2");
    assert_eq!(directory.file(MAX_FILES - 1).unwrap().name(), "new");
}

#[test]
fn reads_legacy_directory_then_recovers_it_if_packed_update_is_damaged() {
    let mut legacy = [0; SECTOR_BYTES];
    legacy[..8].copy_from_slice(b"NOVA-FS1");
    legacy[8] = 7;
    legacy[16..19].copy_from_slice(&[1, 9, 3]);
    legacy[19..28].copy_from_slice(b"alpha.txt");
    legacy[43..46].copy_from_slice(b"old");
    legacy[508..].copy_from_slice(&0x43ce_ce1du32.to_le_bytes());
    let (_, generation, mut directory) = latest_directory(&[legacy, [0; SECTOR_BYTES]])
        .unwrap()
        .unwrap();
    assert_eq!(generation, 7);
    directory.append("alpha.txt", b"next line").unwrap();
    let mut pair = [legacy, directory.encode(8).unwrap()];
    let (index, generation, current) = latest_directory(&pair).unwrap().unwrap();
    assert_eq!((index, generation), (1, 8));
    assert_eq!(current.find("alpha.txt").unwrap().text(), b"old\nnext line");
    pair[1][32] ^= 1;
    let (index, generation, previous) = latest_directory(&pair).unwrap().unwrap();
    assert_eq!((index, generation), (0, 7));
    assert_eq!(previous.find("alpha.txt").unwrap().text(), b"old");
}

#[test]
fn rejects_overflow_without_changing_the_file() {
    let mut directory = Directory::new();
    let initial = [b'a'; MAX_FILE_TEXT - 2];
    directory.write("a", &initial).unwrap();
    assert_eq!(directory.append("a", b"too much"), Err(FileError::TooLong));
    assert_eq!(directory.find("a").unwrap().text(), initial);
    directory.append("a", b"b").unwrap();
    assert_eq!(directory.write("b", b"no space"), Err(FileError::Full));
    let record = directory.encode(1).unwrap();
    let (_, _, decoded) = latest_directory(&[record, [0; SECTOR_BYTES]])
        .unwrap()
        .unwrap();
    let text = decoded.find("a").unwrap().text();
    assert_eq!(text.len(), MAX_FILE_TEXT);
    assert_eq!(&text[initial.len()..], b"\nb");

    let mut directory = Directory::new();
    directory.write("a", &[b'a'; MAX_FILE_TEXT - 8]).unwrap();
    directory.write("b", b"keep").unwrap();
    assert_eq!(directory.append("a", b"more"), Err(FileError::Full));
    assert_eq!(directory.find("a").unwrap().text().len(), MAX_FILE_TEXT - 8);
    assert_eq!(directory.find("b").unwrap().text(), b"keep");
}

#[test]
fn snapshots_names_and_exact_byte_lengths_without_file_bodies() {
    use nova_abi::storage::listing::{Entry, Listing, MAX_LIST_BYTES};

    let mut directory = Directory::new();
    let empty = Listing::from_directory(&directory);
    assert!(empty.entries().next().is_none());
    assert!(Listing::decode([0; MAX_LIST_BYTES], 0).is_some());

    directory.write("a.txt", b"abc\ndef").unwrap();
    directory.write("b", b"second").unwrap();
    let snapshot = Listing::from_directory(&directory);
    directory.remove("a.txt").unwrap();

    let mut packet = [0; MAX_LIST_BYTES];
    let length = snapshot.as_bytes().len();
    packet[..length].copy_from_slice(snapshot.as_bytes());
    let received = Listing::decode(packet, length).unwrap();
    assert_eq!(
        received.entries().collect::<Vec<_>>(),
        [
            Entry {
                name: "a.txt",
                size: 7
            },
            Entry { name: "b", size: 6 }
        ],
    );
    assert!(Listing::decode(packet, length - 1).is_none());
    assert!(Listing::decode(packet, MAX_LIST_BYTES + 1).is_none());
    packet[1] = 0;
    packet[2] = 0;
    assert!(Listing::decode(packet, length).is_none());
}

#[test]
fn rejects_a_listing_with_more_than_four_records() {
    use nova_abi::storage::listing::{Listing, MAX_LIST_BYTES};

    let mut packet = [0; MAX_LIST_BYTES];
    let record = [1, 1, 0, b'a'];
    for index in 0..=MAX_FILES {
        let start = index * record.len();
        packet[start..start + record.len()].copy_from_slice(&record);
    }
    assert!(Listing::decode(packet, (MAX_FILES + 1) * record.len()).is_none());
}

#[test]
fn rename_preserves_contents_order_and_both_entries_on_conflict() {
    let mut directory = Directory::new();
    directory.write("first", b"line one\nline two").unwrap();
    directory.write("second", b"other").unwrap();

    assert_eq!(directory.rename("first", "second"), Err(FileError::Exists));
    assert_eq!(
        directory.find("first").unwrap().text(),
        b"line one\nline two"
    );
    assert_eq!(directory.find("second").unwrap().text(), b"other");
    assert_eq!(directory.rename("missing", "new"), Err(FileError::Missing));
    assert_eq!(
        directory.rename("first", "../new"),
        Err(FileError::InvalidName)
    );

    directory.rename("first", "first").unwrap();
    directory.rename("first", "new").unwrap();
    assert!(directory.find("first").is_none());
    assert_eq!(directory.file(0).unwrap().name(), "new");
    assert_eq!(directory.file(0).unwrap().text(), b"line one\nline two");
    assert_eq!(directory.file(1).unwrap().name(), "second");
}

#[test]
fn rename_that_exceeds_packed_space_keeps_the_original_file() {
    let mut directory = Directory::new();
    let text = [b'x'; MAX_FILE_TEXT];
    directory.write("a", &text).unwrap();
    assert_eq!(directory.rename("a", "ab"), Err(FileError::Full));
    assert_eq!(directory.find("a").unwrap().text(), text);
    assert!(directory.find("ab").is_none());
}
