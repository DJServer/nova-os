use nova_abi::storage::files::{Directory, FileError, MAX_FILES, latest_directory};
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
