use nova_abi::desktop_settings::{self, THEME_FILE, Theme};
use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    cache::SectorCache,
    data::{Error, HEADER_SECTORS, IMAGE_BYTES, Kind, MAX_FILE_BYTES, Volume},
    data_volume::DataVolume,
    vfs_packages::SYSTEM,
};

#[derive(Clone)]
struct Disk {
    bytes: Vec<Sector>,
    writes: usize,
    fail_at: Option<usize>,
    acknowledge: bool,
}

impl Disk {
    fn new() -> Self {
        Self {
            bytes: vec![[0; SECTOR_BYTES]; IMAGE_BYTES as usize / SECTOR_BYTES],
            writes: 0,
            fail_at: None,
            acknowledge: true,
        }
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u64) -> Result<Sector, BlockError> {
        self.bytes
            .get(sector as usize)
            .copied()
            .ok_or(BlockError::Device)
    }

    fn write(&mut self, sector: u64, data: &Sector) -> Result<(), BlockError> {
        let fail = self.fail_at == Some(self.writes);
        if fail && self.acknowledge {
            return Err(BlockError::Device);
        }
        *self
            .bytes
            .get_mut(sector as usize)
            .ok_or(BlockError::Device)? = *data;
        self.writes += 1;
        if fail {
            Err(BlockError::Device)
        } else {
            Ok(())
        }
    }
}

#[test]
fn desktop_theme_initializes_and_preserves_unknown_records() {
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    assert_eq!(desktop_settings::load(&mut volume), Err(Error::NotFound));
    let system = volume.create(0, SYSTEM, Kind::Directory).unwrap();
    let file = volume.create(system, THEME_FILE, Kind::File).unwrap();
    assert_eq!(desktop_settings::load(&mut volume), Err(Error::NotFound));
    desktop_settings::save(&mut volume, Theme::Contrast).unwrap();
    let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
    assert_eq!(desktop_settings::load(&mut volume), Ok(Theme::Contrast));
    let future_record = b"NOVATH\x02\x01";
    volume.write_at(file, 0, future_record).unwrap();
    assert_eq!(desktop_settings::load(&mut volume), Err(Error::Invalid));
    assert_eq!(
        desktop_settings::save(&mut volume, Theme::Default),
        Err(Error::Invalid)
    );
    let mut actual = [0; 8];
    assert_eq!(volume.read_at(file, 0, &mut actual), Ok(8));
    assert_eq!(&actual, future_record);
}

#[test]
fn interrupted_desktop_theme_update_keeps_the_previous_selection() {
    let mut baseline = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut baseline).unwrap());
    volume.create(0, SYSTEM, Kind::Directory).unwrap();
    desktop_settings::save(&mut volume, Theme::Default).unwrap();
    let mut success = baseline.clone();
    desktop_settings::save(
        &mut DataVolume::from(Volume::open(&mut success).unwrap()),
        Theme::Contrast,
    )
    .unwrap();
    let writes = success.writes - baseline.writes;
    for step in 0..writes {
        let mut disk = baseline.clone();
        disk.fail_at = Some(disk.writes + step);
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        assert_eq!(
            desktop_settings::save(&mut volume, Theme::Contrast),
            Err(Error::Block(BlockError::Device)),
        );
        let mut reopened = DataVolume::from(Volume::open(&mut disk).unwrap());
        assert_eq!(desktop_settings::load(&mut reopened), Ok(Theme::Default));
        disk.fail_at = None;
        let mut reopened = DataVolume::from(Volume::open(&mut disk).unwrap());
        desktop_settings::save(&mut reopened, Theme::Contrast).unwrap();
        assert_eq!(desktop_settings::load(&mut reopened), Ok(Theme::Contrast));
    }
}

#[test]
fn terminal_history_round_trips_shrinks_and_rejects_damage() {
    use nova_abi::{
        terminal::HISTORY_BYTES,
        terminal_history::{self, HISTORY_FILE, RECORD_BYTES},
    };
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    volume.create(0, SYSTEM, Kind::Directory).unwrap();
    let mut out = [0; HISTORY_BYTES];
    assert_eq!(
        terminal_history::load(&mut volume, &mut out),
        Err(Error::NotFound)
    );
    terminal_history::save(&mut volume, b"ls /data\necho \xef\xf0\n").unwrap();
    let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
    assert_eq!(terminal_history::load(&mut volume, &mut out), Ok(17));
    assert_eq!(&out[..17], b"ls /data\necho \xef\xf0\n");
    // A shorter history clears the old logical tail.
    terminal_history::save(&mut volume, b"pwd\n").unwrap();
    assert_eq!(terminal_history::load(&mut volume, &mut out), Ok(4));
    terminal_history::save(&mut volume, b"").unwrap();
    assert_eq!(terminal_history::load(&mut volume, &mut out), Ok(0));
    // Bytes that are not lines of cells are refused.
    for bad in [&b"no newline"[..], b"\n", b"a\n\nb\n", b"tab\there\n"] {
        assert_eq!(
            terminal_history::save(&mut volume, bad),
            Err(Error::Invalid)
        );
    }
    let too_long = vec![b'x'; HISTORY_BYTES + 1];
    assert_eq!(
        terminal_history::save(&mut volume, &too_long),
        Err(Error::Invalid)
    );
    // A damaged record, as after a torn write, loads as invalid.
    terminal_history::save(&mut volume, b"pwd\n").unwrap();
    let file = volume.lookup([SYSTEM, HISTORY_FILE]).unwrap().id;
    volume.write_at(file, 13, b"q").unwrap();
    assert_eq!(
        terminal_history::load(&mut volume, &mut out),
        Err(Error::Invalid)
    );
    let mut full = Vec::new();
    while full.len() + 10 <= HISTORY_BYTES {
        full.extend_from_slice(b"command 1\n");
    }
    terminal_history::save(&mut volume, &full).unwrap();
    assert_eq!(
        terminal_history::load(&mut volume, &mut out),
        Ok(full.len())
    );
    assert!(volume.lookup([SYSTEM, HISTORY_FILE]).unwrap().len <= RECORD_BYTES);
}

#[test]
fn hierarchy_survives_reopen_and_renames_keep_open_object_identity() {
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    let first = volume.create(0, "first", Kind::Directory).unwrap();
    let second = volume.create(first, "second", Kind::Directory).unwrap();
    let file = volume.create(second, "app.elf", Kind::File).unwrap();
    assert_eq!(
        volume.create(second, "app.elf", Kind::File),
        Err(Error::Exists)
    );
    assert_eq!(
        volume.rename(first, second, "cycle"),
        Err(Error::InvalidName)
    );
    assert_eq!(volume.remove(first), Err(Error::NotEmpty));
    assert_eq!(volume.write_at(file, 1, b"gap"), Err(Error::InvalidOffset));
    let mut data: Vec<_> = (0..75_413).map(|index| (index % 251) as u8).collect();
    assert_eq!(volume.write_at(file, 0, &data), Ok(data.len()));
    let offset = 63 * SECTOR_BYTES - 3;
    data[offset..offset + 6].copy_from_slice(b"patch!");
    assert_eq!(volume.write_at(file, offset as u64, b"patch!"), Ok(6));
    volume.rename(file, 0, "moved.elf").unwrap();

    let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
    assert_eq!(
        volume.lookup(["first", "second", "app.elf"]),
        Err(Error::NotFound)
    );
    assert_eq!(volume.lookup(["moved.elf"]).unwrap().id, file);
    assert_eq!(
        volume.lookup(["moved.elf", "child"]),
        Err(Error::NotDirectory)
    );
    let mut output = vec![0xa5; data.len() + 1];
    assert_eq!(volume.read_at(file, 0, &mut output), Ok(data.len()));
    assert_eq!(&output[..data.len()], &data);
    assert_eq!(output[data.len()], 0xa5);
    assert_eq!(volume.read_at(file, u64::MAX, &mut output), Ok(0));
    let mut name = [0xa5; 24];
    assert_eq!(
        volume.next(0, 0, &mut name[..2]),
        Err(Error::BufferTooSmall)
    );
    assert_eq!(volume.next(0, 0, &mut name), Ok(Some((first, 5))));
    assert_eq!(&name[..5], b"first");
    assert_eq!(volume.next(0, first, &mut name), Ok(Some((file, 9))));
    assert_eq!(&name[..9], b"moved.elf");
    assert_eq!(volume.next(0, file, &mut name), Ok(None));
    volume.remove(file).unwrap();
    let new_file = volume.create(0, "moved.elf", Kind::File).unwrap();
    assert!(new_file > file);
    assert_eq!(volume.read_at(file, 0, &mut output), Err(Error::NotFound));
}

#[test]
fn interrupted_range_writes_leave_a_complete_previous_snapshot_and_allow_retry() {
    let mut baseline = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut baseline).unwrap());
    let file = volume.create(0, "document", Kind::File).unwrap();
    let initial = [0xa5; 2 * SECTOR_BYTES];
    volume.write_at(file, 0, &initial).unwrap();
    let offset = SECTOR_BYTES - 2;
    let update = [0x78; 8];
    let mut success = baseline.clone();
    Volume::open(&mut success)
        .unwrap()
        .write_at(file, offset as u64, &update)
        .unwrap();
    let attempt_writes = success.writes - baseline.writes;
    for step in 0..attempt_writes {
        let mut disk = baseline.clone();
        disk.fail_at = Some(disk.writes + step);
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        assert_eq!(
            volume.write_at(file, offset as u64, &update),
            Err(Error::Block(BlockError::Device))
        );
        assert_eq!(
            volume.create(0, "unsafe-retry", Kind::File),
            Err(Error::Invalid)
        );

        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        let mut actual = [0; 2 * SECTOR_BYTES];
        assert_eq!(volume.read_at(file, 0, &mut actual), Ok(initial.len()));
        assert_eq!(actual, initial, "write {step}");

        disk.fail_at = None;
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        volume.write_at(file, offset as u64, &update).unwrap();
        let mut reopened = DataVolume::from(Volume::open(&mut disk).unwrap());
        assert_eq!(reopened.read_at(file, 0, &mut actual), Ok(initial.len()));
        let mut expected = initial;
        expected[offset..offset + update.len()].copy_from_slice(&update);
        assert_eq!(actual, expected);
    }

    // A device can durably publish the root and still fail its acknowledgement.
    let mut disk = baseline.clone();
    disk.fail_at = Some(disk.writes + attempt_writes - 1);
    disk.acknowledge = false;
    let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
    assert_eq!(
        volume.write_at(file, offset as u64, &update),
        Err(Error::Block(BlockError::Device))
    );
    assert_eq!(
        volume.create(0, "unsafe-retry", Kind::File),
        Err(Error::Invalid)
    );
    let mut reopened = DataVolume::from(Volume::open(&mut disk).unwrap());
    let mut actual = [0; 8];
    assert_eq!(reopened.read_at(file, offset as u64, &mut actual), Ok(8));
    assert_eq!(actual, update);
}

#[test]
fn cached_volume_reopens_the_durable_catalog_after_root_acknowledgement_fails() {
    let mut baseline = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut baseline).unwrap());
    let file = volume.create(0, "document", Kind::File).unwrap();
    volume.write_at(file, 0, b"old").unwrap();
    let mut success = baseline.clone();
    Volume::open(&mut success)
        .unwrap()
        .write_at(file, 0, b"new")
        .unwrap();

    for (acknowledge, expected) in [(true, b"old"), (false, b"new")] {
        let mut disk = baseline.clone();
        disk.fail_at = Some(success.writes - 1);
        disk.acknowledge = acknowledge;
        let mut cache = SectorCache::<128>::new();
        let mut volume = DataVolume::from(Volume::open(cache.bind(&mut disk)).unwrap());
        assert_eq!(
            volume.write_at(file, 0, b"new"),
            Err(Error::Block(BlockError::Device))
        );
        let mut reopened = DataVolume::from(Volume::open(cache.bind(&mut disk)).unwrap());
        let mut actual = [0; 3];
        assert_eq!(reopened.read_at(file, 0, &mut actual), Ok(3));
        assert_eq!(&actual, expected);
        assert_eq!(cache.stats().errors, 1);
    }
}

#[test]
fn capacity_is_shared_by_many_binary_files_and_reclaimed_after_removal() {
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    let payload = vec![0x55; MAX_FILE_BYTES];
    let mut files = Vec::new();
    let missing_space = loop {
        let name = format!("package-{}.npkg", files.len());
        let id = volume.create(0, &name, Kind::File).unwrap();
        match volume.write_at(id, 0, &payload) {
            Ok(length) => {
                assert_eq!(length, MAX_FILE_BYTES);
                files.push(id);
            }
            Err(Error::Full) => break id,
            other => panic!("unexpected write result: {other:?}"),
        }
    };
    assert!(files.len() > 24);
    assert_eq!(volume.read_at(missing_space, 0, &mut [0]), Ok(0));
    assert_eq!(
        volume.write_at(files[0], MAX_FILE_BYTES as u64, b"x"),
        Err(Error::TooLong)
    );
    volume.remove(files[0]).unwrap();
    assert_eq!(
        volume.write_at(missing_space, 0, &payload),
        Ok(MAX_FILE_BYTES)
    );
    let mut reopened = DataVolume::from(Volume::open(&mut disk).unwrap());
    let mut last = [0; 3];
    assert_eq!(
        reopened.read_at(missing_space, MAX_FILE_BYTES as u64 - 3, &mut last),
        Ok(3)
    );
    assert_eq!(last, [0x55; 3]);
}

#[test]
fn damaged_latest_root_falls_back_and_damaged_data_is_never_returned() {
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    let file = volume.create(0, "binary", Kind::File).unwrap();
    volume.write_at(file, 0, b"first").unwrap();
    volume.write_at(file, 0, b"lapse").unwrap();

    let mut corrupt = disk.clone();
    let sector = corrupt
        .bytes
        .iter()
        .position(|bytes| bytes.starts_with(b"lapse"))
        .unwrap();
    corrupt.bytes[sector][0] ^= 1;
    let mut mounted = DataVolume::from(Volume::open(&mut corrupt).unwrap());
    assert_eq!(mounted.read_at(file, 0, &mut [0; 5]), Err(Error::Invalid));

    // Generation four was written into slot one.
    disk.bytes[HEADER_SECTORS[1] as usize][0] ^= 1;
    let mut mounted = DataVolume::from(Volume::open(&mut disk).unwrap());
    let mut bytes = [0; 5];
    assert_eq!(mounted.read_at(file, 0, &mut bytes), Ok(5));
    assert_eq!(&bytes, b"first");
}

#[path = "support/package.rs"]
mod package_fixture;

#[test]
fn interrupted_batch_keeps_the_old_registry_and_reuses_durable_sources() {
    use nova_abi::{
        package::{Dependencies, Dependency, Package, Version},
        storage::{installed::RepositoryPackage, vfs_packages},
    };

    let mut baseline = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut baseline).unwrap());
    vfs_packages::initialize(&mut volume).unwrap();
    let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();

    let elf = package_fixture::elf();
    let base1 = package_fixture::encode(&Package::new("base", Version(1, 0, 0), &elf).unwrap());
    let base2 = package_fixture::encode(&Package::new("base", Version(2, 0, 0), &elf).unwrap());
    let needs =
        Dependencies::new("app", [Dependency::new("base", Version(2, 0, 0)).unwrap()]).unwrap();
    let app = package_fixture::encode(
        &Package::new("app", Version(1, 0, 0), &elf)
            .unwrap()
            .with_dependencies(needs)
            .unwrap(),
    );
    packages
        .install_repository(&[RepositoryPackage {
            source: "base-v1.npkg",
            bytes: &base1,
        }])
        .unwrap();
    let batch = [
        RepositoryPackage {
            source: "base-v2.npkg",
            bytes: &base2,
        },
        RepositoryPackage {
            source: "app.npkg",
            bytes: &app,
        },
    ];

    let mut complete = baseline.clone();
    let mut volume = DataVolume::from(Volume::open(&mut complete).unwrap());
    vfs_packages::Packages::open(&mut volume)
        .unwrap()
        .install_repository(&batch)
        .unwrap();
    let writes = complete.writes - baseline.writes;

    for cut in [0, 26, writes / 2, writes - 1] {
        let mut disk = baseline.clone();
        disk.fail_at = Some(disk.writes + cut);
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();
        assert_eq!(
            packages.install_repository(&batch),
            Err(vfs_packages::Error::Data(Error::Block(BlockError::Device)))
        );
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();
        let registry = packages.installed().unwrap();
        assert_eq!(registry.find("base").unwrap().version, Version(1, 0, 0));
        assert!(registry.find("app").is_none());

        disk.fail_at = None;
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();
        packages.install_repository(&batch).unwrap();
        let registry = packages.installed().unwrap();
        assert_eq!(registry.find("base").unwrap().version, Version(2, 0, 0));
        assert_eq!(registry.find("app").unwrap().dependencies, needs);
        assert!(packages.remove_source("base-v1.npkg").is_err());
        assert!(packages.remove("base").is_err());
        packages.remove("app").unwrap();
        assert!(matches!(
            packages.binary_info("base-v1.npkg"),
            Err(vfs_packages::Error::Package(
                nova_abi::storage::volume::Error::File(
                    nova_abi::storage::files::FileError::Missing
                )
            ))
        ));
    }
}

#[test]
fn source_reclamation_and_registry_publication_share_one_durable_root() {
    use nova_abi::{
        package::{Package, Version},
        storage::{installed::RepositoryPackage, vfs_packages, volume},
    };

    let mut baseline = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut baseline).unwrap());
    vfs_packages::initialize(&mut volume).unwrap();
    let elf = package_fixture::elf();
    let old = package_fixture::encode(&Package::new("base", Version(1, 0, 0), &elf).unwrap());
    let new = package_fixture::encode(&Package::new("base", Version(2, 0, 0), &elf).unwrap());
    let old_path = ["system", "sources", "old.npkg"];
    let new_path = ["system", "sources", "new.npkg"];
    let spare_path = ["system", "sources", "spare.npkg"];
    let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();
    packages.store("spare.npkg", &old).unwrap();
    for (source, bytes) in [("old.npkg", &old), ("new.npkg", &new)] {
        packages
            .install_repository(&[RepositoryPackage { source, bytes }])
            .unwrap();
    }
    let old_id = volume.lookup(old_path).unwrap().id;
    let blocks = volume.free_blocks();
    let nodes = volume.free_nodes();

    let mut complete = baseline.clone();
    let mut volume = DataVolume::from(Volume::open(&mut complete).unwrap());
    let source_open = |id| id == old_id;
    assert_eq!(
        vfs_packages::Packages::open(&mut volume)
            .unwrap()
            .with_source_guard(&source_open)
            .remove("base"),
        Err(vfs_packages::Error::Package(volume::Error::BinaryInUse))
    );
    assert_eq!(baseline.bytes, complete.bytes);
    assert_eq!(baseline.writes, complete.writes);
    let mut volume = DataVolume::from(Volume::open(&mut complete).unwrap());
    vfs_packages::Packages::open(&mut volume)
        .unwrap()
        .remove("base")
        .unwrap();
    let writes = complete.writes - baseline.writes;

    // Interrupt every sector write, then separately lose the final root
    // acknowledgement after writing it. Both outcomes must agree after reopen.
    for cut in 0..writes + 1 {
        let durable = cut == writes;
        let mut disk = baseline.clone();
        disk.fail_at = Some(disk.writes + cut.min(writes - 1));
        disk.acknowledge = !durable;
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        assert_eq!(
            vfs_packages::Packages::open(&mut volume)
                .unwrap()
                .remove("base"),
            Err(vfs_packages::Error::Data(Error::Block(BlockError::Device)))
        );
        let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
        let registry = vfs_packages::Packages::open(&mut volume)
            .unwrap()
            .installed()
            .unwrap();
        assert!(volume.lookup(new_path).is_ok());
        assert!(volume.lookup(spare_path).is_ok());
        if durable {
            assert!(registry.find("base").is_none());
            assert_eq!(volume.lookup(old_path), Err(Error::NotFound));
            assert_eq!(volume.free_nodes(), nodes + 1);
            assert_eq!(
                volume.free_blocks(),
                blocks + Volume::<&mut Disk>::blocks_for_file(old.len())
            );
        } else {
            assert_eq!(registry.find("base").unwrap().version, Version(2, 0, 0));
            assert_eq!(volume.lookup(old_path).unwrap().id, old_id);
            assert_eq!(volume.free_nodes(), nodes);
            assert_eq!(volume.free_blocks(), blocks);
        }
    }

    let newest = HEADER_SECTORS
        .into_iter()
        .map(|sector| sector as usize)
        .max_by_key(|&index| u64::from_le_bytes(complete.bytes[index][8..16].try_into().unwrap()))
        .unwrap();
    complete.bytes[newest][0] ^= 1;
    let mut recovered = DataVolume::from(Volume::open(&mut complete).unwrap());
    assert_eq!(recovered.lookup(old_path).unwrap().id, old_id);
    let registry = vfs_packages::Packages::open(&mut recovered)
        .unwrap()
        .installed()
        .unwrap();
    assert_eq!(registry.find("base").unwrap().version, Version(2, 0, 0));
}

#[test]
fn damaged_source_of_the_only_registry_generation_is_reported() {
    use nova_abi::{
        package::{Package, Version},
        storage::{installed::RepositoryPackage, vfs_packages},
    };

    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    vfs_packages::initialize(&mut volume).unwrap();
    let elf = package_fixture::elf();
    let base = package_fixture::encode(&Package::new("base", Version(1, 0, 0), &elf).unwrap());
    vfs_packages::Packages::open(&mut volume)
        .unwrap()
        .install_repository(&[RepositoryPackage {
            source: "base.npkg",
            bytes: &base,
        }])
        .unwrap();

    // Registry slot zero holds generation one and slot one is still blank.
    let sector = disk
        .bytes
        .iter()
        .position(|bytes| bytes.starts_with(&base[..64]))
        .unwrap();
    disk.bytes[sector][0] ^= 1;
    let mut volume = DataVolume::from(Volume::open(&mut disk).unwrap());
    let mut packages = vfs_packages::Packages::open(&mut volume).unwrap();
    assert_eq!(
        packages
            .installed()
            .map(|registry| registry.entries().count()),
        Err(vfs_packages::Error::Data(Error::Invalid))
    );
}

#[test]
fn namespaces_resolve_below_a_directory_and_record_owners() {
    use nova_abi::storage::{data_volume::ROOT, v2};
    let mut disk = Disk::new();
    let sectors = disk.bytes.len() as u64;
    let mut buffers = Box::new(v2::Buffers::new());
    let mut volume = DataVolume::from(
        v2::Volume::format(v2::Sectors::new(&mut disk, sectors), &mut buffers).unwrap(),
    );
    assert!(volume.records_owners());
    let tenant = volume
        .create_owned(ROOT, "tenant", Kind::Directory, 101)
        .unwrap();
    let file = volume
        .create_owned(tenant, "file", Kind::File, 101)
        .unwrap();
    let system = volume.create(ROOT, "shared", Kind::File).unwrap();
    assert_eq!(volume.lookup_from(tenant, ["file"]).unwrap().id, file);
    // Names resolve below the base only.
    assert_eq!(
        volume.lookup_from(tenant, ["tenant"]).map(|node| node.id),
        Err(Error::NotFound)
    );
    assert_eq!(
        volume.lookup_from(tenant, ["shared"]).map(|node| node.id),
        Err(Error::NotFound)
    );
    assert_eq!(volume.lookup_from(tenant, []).unwrap().id, tenant);
    assert_eq!(volume.owner(tenant), Ok(101));
    assert_eq!(volume.owner(file), Ok(101));
    assert_eq!(volume.owner(system), Ok(v2::SYSTEM_OWNER));

    // Version 1 records no owners.
    let mut disk = Disk::new();
    let mut volume = DataVolume::from(Volume::format(&mut disk).unwrap());
    assert!(!volume.records_owners());
    assert_eq!(
        volume.create_owned(ROOT, "tenant", Kind::Directory, 101),
        Err(Error::Invalid)
    );
    let directory = volume.create(ROOT, "tenant", Kind::Directory).unwrap();
    assert_eq!(volume.owner(directory), Ok(v2::SYSTEM_OWNER));
    assert_eq!(volume.lookup_from(ROOT, ["tenant"]).unwrap().id, directory);
    assert_eq!(
        volume.lookup_from(directory, []).map(|node| node.id),
        Err(Error::NotFound)
    );
}

#[test]
fn history_replacement_clears_logical_tail_and_failed_write_keeps_old_record() {
    use nova_abi::{
        terminal::HISTORY_BYTES,
        terminal_history::{self as history, HISTORY_FILE, RECORD_BYTES},
    };
    let mut disk = Disk::new();
    let mut v = DataVolume::from(Volume::format(&mut disk).unwrap());
    v.create(0, SYSTEM, Kind::Directory).unwrap();
    let original = b"example-private-line\n".as_slice();
    history::save(&mut v, original).unwrap();
    disk.fail_at = Some(disk.writes);
    let mut v = DataVolume::from(Volume::open(&mut disk).unwrap());
    assert!(history::save(&mut v, b"").is_err());
    disk.fail_at = None;
    let mut v = DataVolume::from(Volume::open(&mut disk).unwrap());
    let mut out = [0; HISTORY_BYTES];
    assert_eq!(history::load(&mut v, &mut out), Ok(original.len()));
    assert_eq!(&out[..original.len()], original);
    for replacement in [b"ls\n".as_slice(), b""] {
        let mut v = DataVolume::from(Volume::open(&mut disk).unwrap());
        history::save(&mut v, replacement).unwrap();
        let mut v = DataVolume::from(Volume::open(&mut disk).unwrap());
        let file = v.lookup([SYSTEM, HISTORY_FILE]).unwrap();
        let mut raw = [1; RECORD_BYTES];
        assert_eq!(v.read_at(file.id, 0, &mut raw), Ok(RECORD_BYTES));
        let payload = &raw[RECORD_BYTES - HISTORY_BYTES..];
        assert_eq!(&payload[..replacement.len()], replacement);
        assert!(payload[replacement.len()..].iter().all(|&b| b == 0));
    }
}
