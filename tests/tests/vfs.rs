use nova_abi::{
    ramfs::MAGIC,
    vfs::{
        BootMount, Error, Handles, MAX_HANDLES, MAX_PATH, MAX_READ, Path, READ, TRAVERSE, WRITE,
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
    let mut handles = Handles::<1>::new();
    let root = handles.open(0, &mount, path("/"), TRAVERSE).unwrap();
    let boot = handles.open(0, &mount, path("/boot"), TRAVERSE).unwrap();
    let file = handles
        .open(0, &mount, path("/boot/hello.elf"), READ)
        .unwrap();
    let mut output = [0xa5; 24];
    assert_eq!(
        handles.next(0, root, &mut output[..3]),
        Err(Error::BufferTooSmall)
    );
    assert_eq!(output, [0xa5; 24]);
    assert_eq!(handles.next(0, root, &mut output), Ok(4));
    assert_eq!(&output[..4], b"boot");
    assert_eq!(handles.next(0, root, &mut output), Ok(0));
    assert_eq!(handles.next(0, boot, &mut output), Ok(9));
    assert_eq!(&output[..9], b"hello.elf");
    assert_eq!(output[9..], [0xa5; 15]);
    assert_eq!(handles.next(0, boot, &mut output), Ok(0));
    assert_eq!(handles.read(0, boot, &mut output), Err(Error::IsDirectory));
    assert_eq!(handles.next(0, file, &mut output), Err(Error::NotDirectory));
    assert_eq!(handles.read(0, file, &mut output[..0]), Ok(0));
    assert_eq!(handles.read(0, file, &mut output), Ok(3));
    assert_eq!(&output[..3], b"ELF");
    assert_eq!(handles.read(0, file, &mut output), Ok(0));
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
        assert_eq!(handles.open(0, &mount, path(name), rights), Err(expected));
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
    let mut handles = Handles::<1>::new();
    let file = path("/boot/large.elf");
    let first = handles.open(0, &mount, file, READ).unwrap();
    let second = handles.open(0, &mount, file, READ).unwrap();
    let mut output = [0xa5; MAX_READ + 1];
    for chunk in data.chunks(MAX_READ) {
        output.fill(0xa5);
        assert_eq!(handles.read(0, first, &mut output), Ok(chunk.len()));
        assert_eq!(&output[..chunk.len()], chunk);
        assert!(output[chunk.len()..].iter().all(|&byte| byte == 0xa5));
    }
    assert_eq!(handles.read(0, first, &mut output), Ok(0));
    assert_eq!(handles.read(0, second, &mut output[..5]), Ok(5));
    assert_eq!(&output[..5], &data[..5]);
}

#[test]
fn isolates_owners_and_quotas_and_rejects_stale_handles_after_slot_reuse() {
    let mount = BootMount::parse(V1).unwrap();
    let mut handles = Handles::<2>::new();
    let filename = path("/boot/hello.elf");
    let mut owned = [0; MAX_HANDLES];
    owned.fill_with(|| handles.open(0, &mount, filename, READ).unwrap());
    assert_eq!(
        handles.open(0, &mount, filename, READ),
        Err(Error::HandlesFull)
    );
    let other = handles.open(1, &mount, filename, READ).unwrap();
    assert_eq!(
        handles.read(1, owned[0], &mut [0; 3]),
        Err(Error::BadHandle)
    );
    assert_eq!(handles.close(0, other), Err(Error::BadHandle));
    handles.close(0, owned[0]).unwrap();
    let replacement = handles.open(0, &mount, filename, READ).unwrap();
    assert!(replacement > owned[MAX_HANDLES - 1]);
    assert_eq!(handles.close(0, owned[0]), Err(Error::BadHandle));
    handles.retire(0);
    let new = handles.open(0, &mount, filename, READ).unwrap();
    assert!(new > replacement);
    for stale in owned.into_iter().chain([replacement]) {
        assert_eq!(handles.read(0, stale, &mut [0; 3]), Err(Error::BadHandle));
    }
    assert_eq!(handles.read(1, other, &mut [0; 3]), Ok(3));
}

#[test]
fn recovery_revokes_old_data_handles_before_an_inode_can_be_reused() {
    use nova_abi::storage::data::{Kind, Node};

    let mount = BootMount::parse(V1).unwrap();
    let mut handles = Handles::<2>::new();
    let boot = handles
        .open(0, &mount, path("/boot/hello.elf"), READ)
        .unwrap();
    let node = Node {
        id: 7,
        kind: Kind::File,
        len: 5,
    };
    handles.observe_data_generation(8);
    let first = handles.open_data(0, node, READ).unwrap();
    let other = handles.open_data(1, node, WRITE).unwrap();
    handles.observe_data_generation(9);
    assert_eq!(handles.data(0, first).unwrap().unwrap().node.id, 7);
    handles.observe_data_generation(7);
    assert!(matches!(handles.data(0, first), Err(Error::BadHandle)));
    assert!(matches!(handles.data(1, other), Err(Error::BadHandle)));
    assert_eq!(handles.read(0, boot, &mut [0; 3]), Ok(3));
    let recovered = handles.open_data(0, node, READ).unwrap();
    assert!(recovered > other);
}
