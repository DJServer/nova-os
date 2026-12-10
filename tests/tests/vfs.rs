use nova_abi::{
    ramfs::MAGIC,
    vfs::{
        BootMount, Error, Handles, MAX_HANDLES, MAX_PATH, MAX_READ, Path, READ, Row, TRAVERSE,
        WRITE,
    },
};

const V1: &[u8] = b"NOVA-RF1\x01\x09\x03\x00hello.elfELF";

fn path(value: &str) -> Path<'_> {
    Path::parse(value).unwrap()
}

#[test]
fn accepts_only_canonical_absolute_paths() {
    for invalid in [
        "",
        "boot/hello.elf",
        "//",
        "/boot/",
        "/boot//hello.elf",
        "/boot/./hello.elf",
        "/boot/../hello.elf",
        "/boot/hi\\there",
        "/boot/file\0",
        "/boot/файл",
        "/boot/abcdefghijklmnopqrstuvwxyz",
    ] {
        assert!(
            matches!(Path::parse(invalid), Err(Error::InvalidPath)),
            "{invalid:?}"
        );
    }
    let max = format!("/{}abc", format!("{}/", "x".repeat(24)).repeat(5));
    assert_eq!(max.len(), MAX_PATH + 1);
    assert!(Path::parse(&max[..MAX_PATH]).is_ok());
    assert!(matches!(Path::parse(&max), Err(Error::InvalidPath)));
}

#[test]
fn resolves_root_mount_and_legacy_ramfs_with_typed_rights() {
    let mount = BootMount::parse(V1).unwrap();
    let mut handles = Handles::new();
    let mut rows: [Row; 1] = Default::default();
    let root = handles
        .open(&mut rows[0], &mount, path("/"), TRAVERSE)
        .unwrap();
    let boot = handles
        .open(&mut rows[0], &mount, path("/boot"), TRAVERSE)
        .unwrap();
    let file = handles
        .open(&mut rows[0], &mount, path("/boot/hello.elf"), READ)
        .unwrap();
    let mut output = [0xa5; 24];
    assert_eq!(
        rows[0].next(root, &mut output[..3]),
        Err(Error::BufferTooSmall)
    );
    assert_eq!(output, [0xa5; 24]);
    assert_eq!(rows[0].next(root, &mut output), Ok(4));
    assert_eq!(&output[..4], b"boot");
    assert_eq!(rows[0].next(root, &mut output), Ok(0));
    assert_eq!(rows[0].next(boot, &mut output), Ok(9));
    assert_eq!(&output[..9], b"hello.elf");
    assert_eq!(output[9..], [0xa5; 15]);
    assert_eq!(rows[0].next(boot, &mut output), Ok(0));
    assert_eq!(rows[0].read(boot, &mut output), Err(Error::IsDirectory));
    assert_eq!(rows[0].next(file, &mut output), Err(Error::NotDirectory));
    assert_eq!(rows[0].read(file, &mut output[..0]), Ok(0));
    assert_eq!(rows[0].read(file, &mut output), Ok(3));
    assert_eq!(&output[..3], b"ELF");
    assert_eq!(rows[0].read(file, &mut output), Ok(0));
    for (name, rights, expected) in [
        ("/boot", READ, Error::IsDirectory),
        ("/boot/hello.elf", TRAVERSE, Error::NotDirectory),
        ("/boot/hello.elf/child", READ, Error::NotDirectory),
        ("/boot/hello.elf", WRITE, Error::ReadOnly),
        ("/boot", TRAVERSE | WRITE, Error::ReadOnly),
        ("/boot/hello.elf", READ | TRAVERSE, Error::NotDirectory),
        ("/boot/hello.elf", 0, Error::Denied),
        ("/boot/hello.elf", 1 << 63, Error::Denied),
        ("/boot/HELLO.elf", READ, Error::NotFound),
        ("/booth/hello.elf", READ, Error::NotFound),
        ("/data/hello.elf", READ, Error::NotFound),
    ] {
        assert_eq!(
            handles.open(&mut rows[0], &mount, path(name), rights),
            Err(expected)
        );
    }
}

#[test]
fn streams_large_files_with_independent_handle_offsets() {
    let name = b"large.elf";
    let data: Vec<_> = (0..70_003).map(|i| (i % 251) as u8).collect();
    let mut image = MAGIC.to_vec();
    image.extend([1, name.len() as u8]);
    image.extend((data.len() as u32).to_le_bytes());
    image.extend(name);
    image.extend(&data);
    let mount = BootMount::parse(&image).unwrap();
    let mut handles = Handles::new();
    let mut rows: [Row; 1] = Default::default();
    let file = path("/boot/large.elf");
    let first = handles.open(&mut rows[0], &mount, file, READ).unwrap();
    let second = handles.open(&mut rows[0], &mount, file, READ).unwrap();
    let mut output = [0xa5; MAX_READ + 1];
    for chunk in data.chunks(MAX_READ) {
        output.fill(0xa5);
        assert_eq!(rows[0].read(first, &mut output), Ok(chunk.len()));
        assert_eq!(&output[..chunk.len()], chunk);
        assert!(output[chunk.len()..].iter().all(|&byte| byte == 0xa5));
    }
    assert_eq!(rows[0].read(first, &mut output), Ok(0));
    assert_eq!(rows[0].read(second, &mut output[..5]), Ok(5));
    assert_eq!(&output[..5], &data[..5]);
}

#[test]
fn isolates_owners_and_quotas_and_rejects_stale_handles_after_slot_reuse() {
    let mount = BootMount::parse(V1).unwrap();
    let mut handles = Handles::new();
    let mut rows: [Row; 2] = Default::default();
    let filename = path("/boot/hello.elf");
    let mut owned = [0; MAX_HANDLES];
    owned.fill_with(|| handles.open(&mut rows[0], &mount, filename, READ).unwrap());
    assert_eq!(
        handles.open(&mut rows[0], &mount, filename, READ),
        Err(Error::HandlesFull)
    );
    let other = handles.open(&mut rows[1], &mount, filename, READ).unwrap();
    assert_eq!(rows[1].read(owned[0], &mut [0; 3]), Err(Error::BadHandle));
    assert_eq!(rows[0].close(other), Err(Error::BadHandle));
    rows[0].close(owned[0]).unwrap();
    let replacement = handles.open(&mut rows[0], &mount, filename, READ).unwrap();
    assert!(replacement > owned[MAX_HANDLES - 1]);
    assert_eq!(rows[0].close(owned[0]), Err(Error::BadHandle));
    rows[0].clear();
    let new = handles.open(&mut rows[0], &mount, filename, READ).unwrap();
    assert!(new > replacement);
    for stale in owned.into_iter().chain([replacement]) {
        assert_eq!(rows[0].read(stale, &mut [0; 3]), Err(Error::BadHandle));
    }
    assert_eq!(rows[1].read(other, &mut [0; 3]), Ok(3));
}

#[test]
fn recovery_revokes_old_data_handles_before_an_inode_can_be_reused() {
    use nova_abi::storage::data::{Kind, Node};

    let mount = BootMount::parse(V1).unwrap();
    let mut handles = Handles::new();
    let mut rows: [Row; 2] = Default::default();
    let boot = handles
        .open(&mut rows[0], &mount, path("/boot/hello.elf"), READ)
        .unwrap();
    let node = Node {
        id: 7,
        kind: Kind::File,
        len: 5,
    };
    assert!(!handles.observe_data_generation(8));
    let first = handles.open_data(&mut rows[0], node, READ).unwrap();
    let other = handles.open_data(&mut rows[1], node, WRITE).unwrap();
    assert!(!handles.observe_data_generation(9));
    assert_eq!(rows[0].data(first).unwrap().unwrap().node.id, 7);
    assert!(handles.observe_data_generation(7));
    rows.iter_mut().for_each(Row::revoke_data);
    assert!(matches!(rows[0].data(first), Err(Error::BadHandle)));
    assert!(matches!(rows[1].data(other), Err(Error::BadHandle)));
    assert_eq!(rows[0].read(boot, &mut [0; 3]), Ok(3));
    let recovered = handles.open_data(&mut rows[0], node, READ).unwrap();
    assert!(recovered > other);
}
