use nova_abi::ramfs::{Archive, MAGIC};

fn image(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(files.len() as u8);
    for &(name, file) in files {
        bytes.push(name.len() as u8);
        bytes.extend_from_slice(&(file.len() as u32).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(file);
    }
    bytes
}

#[test]
fn finds_named_files_and_rejects_truncated_extents() {
    let bytes = image(&[("hello.elf", b"hello"), ("second.elf", b"second")]);
    let archive = Archive::parse(&bytes).unwrap();
    let entries: Vec<_> = archive
        .files()
        .map(|file| (file.name, file.bytes))
        .collect();
    assert_eq!(
        entries,
        [
            ("hello.elf", b"hello".as_slice()),
            ("second.elf", b"second")
        ]
    );
    assert!(archive.file(2).is_none());
    assert!(archive.file(usize::MAX).is_none());
    for end in 0..bytes.len() {
        assert!(Archive::parse(&bytes[..end]).is_err());
    }
}

#[test]
fn rejects_duplicate_keys_traversal_and_trailing_bytes() {
    assert!(Archive::parse(&image(&[("same.elf", b"a"), ("same.elf", b"b")])).is_err());
    for name in ["../hello.elf", "inner/hello.elf", "hello world.elf", ""] {
        assert!(Archive::parse(&image(&[(name, b"bytes")])).is_err());
    }
    assert!(Archive::parse(&image(&[("empty.elf", b"")])).is_err());
    let mut bytes = image(&[("hello.elf", b"hello")]);
    bytes.push(0);
    assert!(Archive::parse(&bytes).is_err());
}

#[test]
fn reads_a_large_v2_file_and_preserves_v1() {
    let large = vec![0x5a; 70_000];
    let v2 = image(&[("large.elf", &large)]);
    let archive = Archive::parse(&v2).unwrap();
    assert_eq!(archive.file(0).unwrap().bytes, large);

    let v1 = b"NOVA-RF1\x01\x09\x03\x00hello.elfELF";
    let archive = Archive::parse(v1).unwrap();
    assert_eq!(archive.file(0).unwrap().bytes, b"ELF");
}
