use nova_abi::storage::{
    DISK_BYTES, SECTOR_BYTES, Sector,
    binary::{MAX_BINARY_BYTES, MAX_BINARY_FILES},
    block::{BlockDevice, Error as BlockError},
    files::FileError,
    header,
    installed::{REGISTRY_SECTORS, Registration, RepositoryPackage},
    volume::{Error, Volume},
};

struct Disk {
    sectors: Vec<Sector>,
    writes_left: Option<usize>,
}

impl Disk {
    fn new() -> Self {
        let mut sectors = vec![[0; SECTOR_BYTES]; DISK_BYTES as usize / SECTOR_BYTES];
        sectors[0] = header();
        Self {
            sectors,
            writes_left: None,
        }
    }
}

impl BlockDevice for &mut Disk {
    fn read(&mut self, sector: u32) -> Result<Sector, BlockError> {
        self.sectors
            .get(sector as usize)
            .copied()
            .ok_or(BlockError::Device)
    }

    fn write(&mut self, sector: u32, data: &Sector) -> Result<(), BlockError> {
        if let Some(left) = &mut self.writes_left {
            *left = left.checked_sub(1).ok_or(BlockError::Device)?;
        }
        *self
            .sectors
            .get_mut(sector as usize)
            .ok_or(BlockError::Device)? = *data;
        Ok(())
    }
}

#[test]
fn stores_full_binary_files_and_reads_unaligned_ranges() {
    let mut disk = Disk::new();
    let mut volume = Volume::open(&mut disk).unwrap();
    let payload: Vec<u8> = (0..MAX_BINARY_BYTES).map(|offset| offset as u8).collect();
    for index in 0..MAX_BINARY_FILES {
        let name = format!("{index}.npkg");
        volume.store_binary(&name, &payload).unwrap();
    }
    assert_eq!(
        volume.store_binary("extra.npkg", b"x"),
        Err(Error::File(FileError::Full))
    );
    assert_eq!(
        volume.store_binary("0.npkg", &vec![0; MAX_BINARY_BYTES + 1]),
        Err(Error::File(FileError::TooLong))
    );
    let mut file = volume.open_binary("3.npkg").unwrap();
    assert_eq!(file.info().bytes, MAX_BINARY_BYTES);
    let mut range = [0xa5; 20];
    assert_eq!(file.read_at(510, &mut range).unwrap(), 20);
    assert_eq!(range, payload[510..530]);
    range.fill(0xa5);
    assert_eq!(
        file.read_at((MAX_BINARY_BYTES - 3) as u64, &mut range)
            .unwrap(),
        3
    );
    assert_eq!(range[..3], payload[MAX_BINARY_BYTES - 3..]);
    assert_eq!(range[3..], [0xa5; 17]);
    assert_eq!(file.read_at(u64::MAX, &mut range).unwrap(), 0);
}

#[test]
fn interrupted_publication_and_damaged_payload_keep_the_previous_binary() {
    let mut disk = Disk::new();
    let mut volume = Volume::open(&mut disk).unwrap();
    volume.write_note(b"old note").unwrap();
    volume
        .update_directory(|directory| directory.write("plan.txt", b"old file"))
        .unwrap();
    let original = volume.store_binary("echo.npkg", b"older version").unwrap();
    let sectors_before = disk.sectors[..39].to_vec();

    // A 700-byte replacement uses an invalidation, two payload writes and a final header.
    for writes_left in 0..4 {
        disk.writes_left = Some(writes_left);
        let mut volume = Volume::open(&mut disk).unwrap();
        assert_eq!(
            volume.store_binary("echo.npkg", &[0xfe; 700]),
            Err(Error::Block(BlockError::Device))
        );
        assert_eq!(volume.open_binary("echo.npkg").unwrap().info(), original);
    }
    disk.writes_left = None;
    let mut volume = Volume::open(&mut disk).unwrap();
    volume.store_binary("echo.npkg", &[0xfe; 700]).unwrap();

    // Slot zero's alternate payload starts after the first maximum-sized extent.
    disk.sectors[47 + MAX_BINARY_BYTES.div_ceil(SECTOR_BYTES)][0] ^= 1;
    let mut volume = Volume::open(&mut disk).unwrap();
    let mut file = volume.open_binary("echo.npkg").unwrap();
    let mut bytes = [0; 13];
    assert_eq!(file.read_at(0, &mut bytes).unwrap(), 13);
    assert_eq!(&bytes, b"older version");
    assert_eq!(&disk.sectors[..39], sectors_before);
}

#[test]
fn registry_and_source_remain_consistent_when_publication_is_interrupted() {
    let mut disk = Disk::new();
    let mut volume = Volume::open(&mut disk).unwrap();
    let info = volume
        .store_binary("inbox.npkg", b"staged package")
        .unwrap();
    let entry = Registration::new("echo", "inbox.npkg", "2.4.6".parse().unwrap(), info).unwrap();

    // A damaged first registry write can recover the previous empty state.
    disk.sectors[REGISTRY_SECTORS[0] as usize][0] = 1;
    let mut volume = Volume::open(&mut disk).unwrap();
    assert!(
        volume
            .installed_packages()
            .unwrap()
            .entries()
            .next()
            .is_none()
    );
    volume
        .update_packages(|registry| registry.install(entry))
        .unwrap();
    assert_eq!(
        volume.update_packages(|registry| registry.install(entry)),
        Err(Error::File(FileError::Exists))
    );
    assert_eq!(
        volume.store_binary("inbox.npkg", b"replacement"),
        Err(Error::BinaryInUse)
    );

    disk.writes_left = Some(0);
    let mut volume = Volume::open(&mut disk).unwrap();
    assert_eq!(
        volume.update_packages(|registry| registry.remove("echo")),
        Err(Error::Block(BlockError::Device))
    );
    assert_eq!(
        volume
            .installed_packages()
            .unwrap()
            .find("echo")
            .unwrap()
            .binary,
        info
    );
    disk.writes_left = None;
    let mut volume = Volume::open(&mut disk).unwrap();
    volume
        .update_packages(|registry| registry.remove("echo"))
        .unwrap();
    assert!(volume.installed_packages().unwrap().find("echo").is_none());

    // Damage the removal record and verify the preceding installation returns.
    disk.sectors[REGISTRY_SECTORS[1] as usize][0] ^= 1;
    let mut volume = Volume::open(&mut disk).unwrap();
    let registry = volume.installed_packages().unwrap();
    let reloaded = registry.find("echo").unwrap();
    assert_eq!(reloaded.version.to_string(), "2.4.6");
    assert_eq!(reloaded.source(), "inbox.npkg");
    assert_eq!(
        volume.open_binary(reloaded.source()).unwrap().info(),
        reloaded.binary
    );
}

#[test]
fn package_update_uses_numeric_versions_and_preserves_the_recoverable_source() {
    let mut disk = Disk::new();
    let mut volume = Volume::open(&mut disk).unwrap();
    let old = volume.store_binary("old.npkg", b"old executable").unwrap();
    let new = volume.store_binary("new.npkg", b"new executable").unwrap();
    let old_entry = Registration::new("tool", "old.npkg", "1.9.0".parse().unwrap(), old).unwrap();
    let new_entry = Registration::new("tool", "new.npkg", "1.10.0".parse().unwrap(), new).unwrap();
    assert_eq!(
        volume.update_package(new_entry),
        Err(Error::PackageNotInstalled)
    );
    volume
        .update_packages(|registry| registry.install(old_entry))
        .unwrap();
    assert_eq!(
        volume.update_package(old_entry),
        Err(Error::PackageVersionNotNewer)
    );

    disk.writes_left = Some(0);
    let mut volume = Volume::open(&mut disk).unwrap();
    assert_eq!(
        volume.update_package(new_entry),
        Err(Error::Block(BlockError::Device))
    );
    assert_eq!(
        volume
            .installed_packages()
            .unwrap()
            .find("tool")
            .unwrap()
            .binary,
        old
    );

    disk.writes_left = None;
    let mut volume = Volume::open(&mut disk).unwrap();
    volume.update_package(new_entry).unwrap();
    assert_eq!(
        volume.update_package(old_entry),
        Err(Error::PackageVersionNotNewer)
    );
    assert_eq!(
        volume
            .installed_packages()
            .unwrap()
            .find("tool")
            .unwrap()
            .binary,
        new
    );
    assert_eq!(
        volume.store_binary("new.npkg", b"changed"),
        Err(Error::BinaryInUse)
    );
    assert_eq!(
        volume.store_binary("old.npkg", b"changed"),
        Err(Error::BinaryInUse)
    );

    disk.sectors[REGISTRY_SECTORS[1] as usize][0] ^= 1;
    let mut volume = Volume::open(&mut disk).unwrap();
    assert_eq!(
        volume
            .installed_packages()
            .unwrap()
            .find("tool")
            .unwrap()
            .binary,
        old
    );
    assert_eq!(volume.open_binary("old.npkg").unwrap().info(), old);

    volume.update_package(new_entry).unwrap();
    // A later registry snapshot replaces the fallback reference to the old version.
    let other_info = volume
        .store_binary("other.npkg", b"other executable")
        .unwrap();
    let other =
        Registration::new("other", "other.npkg", "1.0.0".parse().unwrap(), other_info).unwrap();
    volume
        .update_packages(|registry| registry.install(other))
        .unwrap();
    volume
        .store_binary("old.npkg", b"released staging slot")
        .unwrap();
}

#[path = "support/package.rs"]
mod package_fixture;

#[test]
fn interrupted_repository_batch_preserves_registry_and_can_retry() {
    use nova_abi::package::{Dependencies, Dependency, Package, Version};

    let elf = package_fixture::elf();
    let old = package_fixture::encode(&Package::new("base", Version(1, 0, 0), &elf).unwrap());
    let upgraded = package_fixture::encode(&Package::new("base", Version(1, 10, 0), &elf).unwrap());
    let requires =
        Dependencies::new("app", [Dependency::new("base", Version(1, 1, 0)).unwrap()]).unwrap();
    let app = package_fixture::encode(
        &Package::new("app", Version(1, 0, 0), &elf)
            .unwrap()
            .with_dependencies(requires)
            .unwrap(),
    );
    let batch = [
        RepositoryPackage {
            source: "app.npkg",
            bytes: &app,
        },
        RepositoryPackage {
            source: "base-new.npkg",
            bytes: &upgraded,
        },
    ];
    let source_writes: usize = batch
        .iter()
        .map(|package| 2 + package.bytes.len().div_ceil(SECTOR_BYTES))
        .sum();
    for writes_left in 0..=source_writes {
        let mut disk = Disk::new();
        let mut volume = Volume::open(&mut disk).unwrap();
        let info = volume.store_binary("base-old.npkg", &old).unwrap();
        let base = Registration::new("base", "base-old.npkg", Version(1, 0, 0), info).unwrap();
        volume
            .update_packages(|registry| registry.install(base))
            .unwrap();

        disk.writes_left = Some(writes_left);
        let mut volume = Volume::open(&mut disk).unwrap();
        assert_eq!(
            volume.install_repository(&batch),
            Err(Error::Block(BlockError::Device))
        );
        let registry = volume.installed_packages().unwrap();
        assert_eq!(registry.find("base").unwrap().version, Version(1, 0, 0));
        assert!(registry.find("app").is_none());

        disk.writes_left = None;
        let mut volume = Volume::open(&mut disk).unwrap();
        volume.install_repository(&batch).unwrap();
        let registry = volume.installed_packages().unwrap();
        assert_eq!(registry.find("base").unwrap().version, Version(1, 10, 0));
        assert_eq!(registry.find("app").unwrap().dependencies, requires);
        assert_eq!(
            volume.store_binary("base-old.npkg", &app),
            Err(Error::BinaryInUse)
        );
    }
}

/// Returns different payload bytes after the first read of one sector.
struct Changing {
    sectors: Vec<Sector>,
    target: usize,
    reads: usize,
}

impl BlockDevice for &mut Changing {
    fn read(&mut self, sector: u32) -> Result<Sector, BlockError> {
        let mut bytes = *self
            .sectors
            .get(sector as usize)
            .ok_or(BlockError::Device)?;
        if sector as usize == self.target {
            self.reads += 1;
            if self.reads > 1 {
                bytes[0] ^= 1;
            }
        }
        Ok(bytes)
    }

    fn write(&mut self, _: u32, _: &Sector) -> Result<(), BlockError> {
        Err(BlockError::Device)
    }
}

#[test]
fn loading_verifies_the_bytes_it_copies() {
    let mut disk = Disk::new();
    let payload: Vec<u8> = (0..2 * SECTOR_BYTES).map(|i| (i * 7 + 3) as u8).collect();
    let mut volume = Volume::open(&mut disk).unwrap();
    let stored = volume.store_binary("app.npkg", &payload).unwrap();
    let mut scratch = vec![0; MAX_BINARY_BYTES];
    let mut file = volume.open_binary("app.npkg").unwrap();
    assert_eq!(file.read_verified(&mut scratch), Ok(stored));
    assert_eq!(&scratch[..payload.len()], &payload[..]);
    assert_eq!(file.read_verified(&mut scratch[..1]), Err(Error::Invalid));

    let target = disk
        .sectors
        .iter()
        .position(|sector| sector[..] == payload[..SECTOR_BYTES])
        .unwrap();
    let mut device = Changing {
        sectors: disk.sectors,
        target,
        reads: 0,
    };
    // open_binary checks the first read; the copy then sees altered bytes.
    let mut volume = Volume::open(&mut device).unwrap();
    let mut file = volume.open_binary("app.npkg").unwrap();
    assert_eq!(file.read_verified(&mut scratch), Err(Error::Invalid));
}
