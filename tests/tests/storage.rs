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
