use std::{
    fmt::{Debug, Write},
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use nova_abi::{
    package::Package,
    ramfs::MAX_NAME,
    storage::{
        DISK_BYTES, LEGACY_DISK_BYTES, MAX_TEXT, SECTOR_BYTES, Sector,
        binary::{BinaryInfo, MAX_BINARY_FILES},
        block::{BlockDevice, Error as BlockError, Extent, Slice},
        data::{Kind, Volume},
        data_volume::{self, DataVolume},
        gpt::{self, Guid, Partition},
        installed::{Registration, Registry},
        media::{self, VOLUME_SECTORS},
        v2,
        vfs_packages::{self, Packages},
        volume::{self, Volume as LegacyVolume},
    },
};

use crate::{
    Result, read_regular, repository,
    storage::{self, DiskFile},
};

const DIRECTORIES: [&str; 4] = [
    "legacy",
    "legacy/files",
    "legacy/binaries",
    "legacy/registry",
];

#[derive(Clone, Copy)]
pub enum Format {
    Raw,
    Gpt,
}

/// A volume's format version, and for version 2 its size in bytes: the
/// whole raw image or the GPT data partition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Version {
    V1,
    V2(u64),
}

/// The default size of a version-2 volume.
pub const V2_BYTES: u64 = 64 * 1024 * 1024;

pub const GPT_SECTORS: u64 = 20 * 1024 * 1024 / SECTOR_BYTES as u64;
pub const GPT_START: u64 = 2048;
type HostDisk = Slice<DiskFile>;
pub type HostVolume = DataVolume<'static, HostDisk>;

pub fn create(path: &Path, format: Format) -> Result<()> {
    create_version(path, format, Version::V1)
}

pub fn create_version(path: &Path, format: Format, version: Version) -> Result<()> {
    let path = storage::disk_path(path)?;
    let _lock = storage::lock_disk(&path)?;
    build(&path, format, version, true, |_| Ok(()), |_| Ok(()))?;
    println!("Created VFS volume {} ({version:?})", path.display());
    Ok(())
}

/// Copy a version-1 volume into a new version-2 volume of `bytes` bytes.
pub fn migrate(source: &Path, target: &Path, format: Format, bytes: u64) -> Result<()> {
    let source = storage::disk_path(source)?;
    let target = storage::disk_path(target)?;
    if source == target {
        return Err("source and destination must be separate volume images".into());
    }
    let _source_lock = storage::lock_disk(&source)?;
    let _target_lock = storage::lock_disk(&target)?;
    if target.try_exists()? {
        return Err("the destination volume already exists".into());
    }
    let (disk, layout) = image(File::open(&source)?)?;
    if layout.format == data_volume::Format::V2 {
        return migrate_v2(open_disk(disk, layout)?, &target, format, bytes);
    }
    let mut source: HostVolume = storage_result(Volume::open(disk))?.into();
    let expected = tree(&mut source)?;
    let DataVolume::V1(mut from) = source else {
        unreachable!("a version-1 source");
    };
    let copied = std::cell::Cell::new(0);
    build(
        &target,
        format,
        Version::V2(bytes),
        false,
        |volume| {
            let DataVolume::V2(to) = volume else {
                unreachable!("a version-2 build");
            };
            copied.set(storage_result(v2::migrate(&mut from, to))?);
            Ok(())
        },
        |volume| {
            if tree(volume)? != expected {
                return Err("the migrated volume differs from its source".into());
            }
            Ok(())
        },
    )?;
    println!(
        "Migrated and verified {} nodes at {}",
        copied.get(),
        target.display()
    );
    Ok(())
}

/// Copy a version-2 volume of any revision into a new one of the current
/// revision, with every record's owner and the quotas of the owners that
/// hold records (ADR 0129).
fn migrate_v2(mut source: HostVolume, target: &Path, format: Format, bytes: u64) -> Result<()> {
    let expected = tree(&mut source)?;
    let owners = owners(&mut source)?;
    let mut quotas = std::collections::BTreeMap::new();
    for &(_, owner) in &owners {
        if let std::collections::btree_map::Entry::Vacant(entry) = quotas.entry(owner) {
            entry.insert(storage_result(source.quota(owner))?);
        }
    }
    let copied = std::cell::Cell::new(0);
    build(
        target,
        format,
        Version::V2(bytes),
        false,
        |volume| {
            // Parents come before children in the sorted list.
            let mut ids = std::collections::HashMap::from([(String::new(), data_volume::ROOT)]);
            let contents: std::collections::HashMap<_, _> = expected.iter().cloned().collect();
            for (path, owner) in &owners {
                let (parent, name) = path.rsplit_once('/').ok_or("a path without a parent")?;
                let parent = *ids.get(parent).ok_or("a path before its parent")?;
                let kind = if contents[path].is_some() {
                    Kind::File
                } else {
                    Kind::Directory
                };
                let id = storage_result(volume.create_owned(parent, name, kind, *owner))?;
                if let Some(bytes) = &contents[path] {
                    let mut offset = 0;
                    for chunk in bytes.chunks(v2::MAX_WRITE) {
                        storage_result(volume.write_at(id, offset, chunk))?;
                        offset += chunk.len() as u64;
                    }
                }
                ids.insert(path.clone(), id);
                copied.set(copied.get() + 1);
            }
            for (&owner, quota) in &quotas {
                storage_result(volume.set_quota(owner, quota.guarantee, quota.limit))?;
                storage_result(volume.set_record_limit(owner, quota.record_limit))?;
            }
            Ok(())
        },
        |volume| {
            if tree(volume)? != expected || self::owners(volume)? != owners {
                return Err("the migrated volume differs from its source".into());
            }
            Ok(())
        },
    )?;
    println!(
        "Migrated and verified {} nodes with their owners at {}",
        copied.get(),
        target.display()
    );
    Ok(())
}

/// Every path of a volume with its contents, or none for a directory.
pub fn tree<D: BlockDevice>(
    volume: &mut DataVolume<'_, D>,
) -> Result<Vec<(String, Option<Vec<u8>>)>> {
    let mut found = Vec::new();
    let mut pending = vec![(0_u64, String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let mut cursor = 0;
        let mut name = [0; MAX_NAME];
        while let Some((next, child, length)) =
            storage_result(volume.next_child(directory, cursor, &mut name))?
        {
            cursor = next;
            let path = format!("{prefix}/{}", std::str::from_utf8(&name[..length])?);
            let node = storage_result(volume.node(child))?;
            match node.kind {
                Kind::Directory => {
                    found.push((path.clone(), None));
                    pending.push((child, path));
                }
                Kind::File => {
                    let mut bytes = vec![0; node.len];
                    storage_result(volume.read_at(child, 0, &mut bytes))?;
                    found.push((path, Some(bytes)));
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Every path of a volume with its owner, sorted. Version 1 records none,
/// so all its nodes are the system's (ADR 0128).
pub fn owners<D: BlockDevice>(volume: &mut DataVolume<'_, D>) -> Result<Vec<(String, u64)>> {
    let mut found = Vec::new();
    let mut pending = vec![(0_u64, String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let mut cursor = 0;
        let mut name = [0; MAX_NAME];
        while let Some((next, child, length)) =
            storage_result(volume.next_child(directory, cursor, &mut name))?
        {
            cursor = next;
            let path = format!("{prefix}/{}", std::str::from_utf8(&name[..length])?);
            found.push((path.clone(), storage_result(volume.owner(child))?));
            if storage_result(volume.node(child))?.kind == Kind::Directory {
                pending.push((child, path));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Open a volume image to change it.
pub fn open_writable(path: &Path) -> Result<HostVolume> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let (disk, layout) = image(file)?;
    open_disk(disk, layout)
}

/// Working memory for one open version-2 volume of the tool.
fn buffers() -> &'static mut v2::Buffers {
    Box::leak(Box::new(v2::Buffers::new()))
}

pub fn open(path: &Path) -> Result<HostVolume> {
    let (disk, layout) = image(File::open(path)?)?;
    open_disk(disk, layout)
}

fn open_disk(disk: HostDisk, layout: media::Layout) -> Result<HostVolume> {
    storage_result(DataVolume::open(disk, layout.extent.sectors(), buffers()))
}

pub fn recognized_image(path: &Path) -> Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let first = storage_result(DiskFile(file).read(0))?;
    Ok(data_volume::format_of(&first).is_some() || gpt::has_protective_entry(&first))
}

fn image(file: File) -> Result<(HostDisk, media::Layout)> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || !metadata.len().is_multiple_of(SECTOR_BYTES as u64) {
        return Err("expected a regular image with 512-byte sectors".into());
    }
    let mut disk = DiskFile(file);
    let layout = storage_result(media::discover(
        &mut disk,
        metadata.len() / SECTOR_BYTES as u64,
    ))?;
    Ok((Slice::new(disk, layout.extent), layout))
}

pub fn put_binary(path: &Path, name: &str, bytes: &[u8]) -> Result<BinaryInfo> {
    with_packages(path, |packages| storage_result(packages.store(name, bytes)))
}

/// Store the package `bytes` as `source` in the volume's package store and
/// register it, as `pkg install` does in NovaOS (ADR 0131).
pub fn install_package(path: &Path, source: &str, bytes: &[u8]) -> Result<()> {
    let package = Package::parse(bytes).map_err(|error| format!("invalid package: {error}"))?;
    with_packages(path, |packages| {
        let info = storage_result(packages.store(source, bytes))?;
        let mut registration = Registration::new(package.name(), source, package.version(), info)
            .map_err(|error| format!("invalid registration: {error:?}"))?;
        registration.dependencies = package.dependencies();
        storage_result(packages.register(registration, false))
    })
}

pub fn remove_binary(path: &Path, name: &str) -> Result<()> {
    with_packages(path, |packages| {
        storage_result(packages.remove_source(name))
    })
}

pub fn damage_package_snapshot(path: &Path) -> Result<()> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let (disk, layout) = image(file)?;
    let mut volume = open_disk(disk, layout)?;
    let file = storage_result(volume.lookup([vfs_packages::SYSTEM, "registry"]))?;
    let slot_length = (file.len / 2) as u64;
    let mut latest = (0, 0);
    for offset in [0, slot_length] {
        let mut generation = [0; 8];
        storage_result(volume.read_at(file.id, offset + 8, &mut generation))?;
        latest = latest.max((u64::from_le_bytes(generation), offset));
    }
    if latest.0 == 0 {
        return Err("expected two populated VFS registry snapshots".into());
    }
    storage_result(volume.write_at(file.id, latest.1, &[0; 8]))?;
    Ok(())
}

fn with_packages<T>(
    path: &Path,
    operation: impl FnOnce(&mut Packages<'_, 'static, HostDisk>) -> Result<T>,
) -> Result<T> {
    let path = storage::disk_path(path)?;
    let _lock = storage::lock_disk(&path)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let (disk, layout) = image(file)?;
    let mut volume = open_disk(disk, layout)?;
    operation(&mut storage_result(Packages::open(&mut volume))?)
}

pub fn import_legacy(source: &Path, target: &Path, format: Format) -> Result<()> {
    let source = source.canonicalize()?;
    let target = storage::disk_path(target)?;
    if source == target {
        return Err("source and destination must be separate disk images".into());
    }
    let _source_lock = storage::lock_disk(&source)?;
    let _target_lock = storage::lock_disk(&target)?;
    let source_image = read_regular(&source, DISK_BYTES as usize)?;
    if !matches!(source_image.len() as u64, LEGACY_DISK_BYTES | DISK_BYTES) {
        return Err("expected a 1 MiB or 4 MiB legacy disk".into());
    }
    let inventory = inventory(&source_image)?;
    if target.try_exists()? {
        let (disk, layout) = image(File::open(&target)?)?;
        if matches!(format, Format::Gpt) != layout.tables.is_some() {
            return Err("the existing import uses a different disk layout".into());
        }
        verify(&mut open_disk(disk, layout)?, &inventory.files)?;
        println!("Existing import verified at {}", target.display());
        return Ok(());
    }
    build(
        &target,
        format,
        Version::V1,
        true,
        |volume| {
            for path in DIRECTORIES {
                let (parent, name) = destination(volume, path)?;
                storage_result(volume.create(parent, name, Kind::Directory))?;
            }
            for (path, bytes) in &inventory.files {
                let (parent, name) = destination(volume, path)?;
                let id = storage_result(volume.create(parent, name, Kind::File))?;
                storage_result(volume.write_at(id, 0, bytes))?;
            }
            if let Some((current, previous)) = &inventory.registry {
                let mut packages = storage_result(Packages::open(volume))?;
                for (path, bytes) in &inventory.files {
                    if let Some(source) = path.strip_prefix("legacy/binaries/") {
                        storage_result(packages.store(source, bytes))?;
                    }
                }
                storage_result(packages.import(current, previous.as_ref()))?;
            }
            Ok(())
        },
        |volume| {
            verify(volume, &inventory.files)?;
            if let Some((current, _)) = &inventory.registry {
                let mut packages = storage_result(Packages::open(volume))?;
                let actual = storage_result(packages.installed())?;
                if current.entries().count() != actual.entries().count()
                    || current.entries().any(|entry| {
                        actual.find(entry.name()).is_none_or(|active| {
                            entry.version != active.version
                                || entry.source() != active.source()
                                || entry.dependencies != active.dependencies
                                || entry.binary != active.binary
                        })
                    })
                {
                    return Err("the migrated package registry differs from its source".into());
                }
            }
            Ok(())
        },
    )?;
    println!(
        "Imported and verified {} files at {}",
        inventory.files.len(),
        target.display()
    );
    Ok(())
}

fn build(
    target: &Path,
    format: Format,
    version: Version,
    initialize: bool,
    populate: impl FnOnce(&mut HostVolume) -> Result<()>,
    verify: impl FnOnce(&mut HostVolume) -> Result<()>,
) -> Result<()> {
    let volume_sectors = match version {
        Version::V1 => VOLUME_SECTORS,
        Version::V2(bytes) if bytes % SECTOR_BYTES as u64 == 0 => bytes / SECTOR_BYTES as u64,
        Version::V2(_) => return Err("a volume's size must be whole sectors".into()),
    };
    let parent = target.parent().ok_or("expected a volume directory")?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".nova-volume-{}-{nonce}.img", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let staging = Staging(temporary);
    let mut disk = DiskFile(file.try_clone()?);
    let extent = match format {
        Format::Raw => {
            file.set_len(volume_sectors * SECTOR_BYTES as u64)?;
            Extent::new(0, volume_sectors - 1, volume_sectors).ok_or("an empty volume")?
        }
        Format::Gpt => {
            // The partition and both tables, at least the 20 MiB of version 1.
            let sectors = (GPT_START + volume_sectors + 64).max(GPT_SECTORS);
            file.set_len(sectors * SECTOR_BYTES as u64)?;
            let extent = Extent::new(GPT_START, GPT_START + volume_sectors - 1, sectors)
                .ok_or("an empty volume")?;
            let mut random = File::open("/dev/urandom")?;
            let disk_id = guid(&mut random)?;
            let partition = Partition {
                id: guid(&mut random)?,
                kind: gpt::DATA_TYPE,
                extent,
            };
            storage_result(gpt::format(&mut disk, sectors, disk_id, &[partition]))?;
            extent
        }
    };
    let disk = Slice::new(disk, extent);
    let mut volume: HostVolume = match version {
        Version::V1 => storage_result(Volume::format(disk))?.into(),
        Version::V2(_) => storage_result(v2::Volume::format(
            v2::Sectors::new(disk, extent.sectors()),
            buffers(),
        ))?
        .into(),
    };
    if initialize {
        storage_result(vfs_packages::initialize(&mut volume))?;
    }
    populate(&mut volume)?;
    drop(volume);
    file.sync_all()?;
    drop(file);
    verify(&mut open(&staging.0)?)?;
    // The link is the activation point. It cannot replace an existing path.
    fs::hard_link(&staging.0, target)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn guid(random: &mut File) -> Result<Guid> {
    let mut bytes = [0; 16];
    random.read_exact(&mut bytes)?;
    bytes[7] = (bytes[7] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(bytes)
}

struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn destination<'a, D: BlockDevice>(
    volume: &mut DataVolume<'_, D>,
    path: &'a str,
) -> Result<(u64, &'a str)> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    let node = storage_result(volume.lookup(parent.split('/').filter(|part| !part.is_empty())))?;
    Ok((node.id, name))
}

type Files = Vec<(String, Vec<u8>)>;

struct Inventory {
    files: Files,
    registry: Option<(Registry, Option<Registry>)>,
}

fn inventory(image: &[u8]) -> Result<Inventory> {
    let mut source = storage_result(LegacyVolume::open(Source(image)))?;
    let mut objects = Vec::new();
    let mut history = None;
    match source.read_note(&mut [0; MAX_TEXT]) {
        Ok(note) => objects.push(("legacy/note.txt".into(), note.to_vec())),
        Err(volume::Error::Empty) => {}
        Err(error) => return Err(format!("legacy note: {error:?}").into()),
    }
    for file in storage_result(source.read_directory())?.files() {
        objects.push((
            format!("legacy/files/{}", file.name()),
            file.text().to_vec(),
        ));
    }
    if image.len() as u64 == DISK_BYTES {
        let mut binaries = Vec::new();
        for slot in 0..MAX_BINARY_FILES {
            let mut name = [0; MAX_NAME];
            if let Some(name) = storage_result(source.binary_name(slot, &mut name))? {
                let mut file = storage_result(source.open_binary(name))?;
                let mut bytes = vec![0; file.info().bytes];
                let info = storage_result(file.read_verified(&mut bytes))?;
                binaries.push((name.to_owned(), info, bytes));
            }
        }
        let (current, previous) = storage_result(source.registry_history())?;
        objects.push((
            "legacy/registry/current.txt".into(),
            registry(&current, &binaries)?,
        ));
        if let Some(previous) = &previous {
            objects.push((
                "legacy/registry/previous.txt".into(),
                registry(previous, &binaries)?,
            ));
        }
        history = Some((current, previous));
        for (name, _, bytes) in binaries {
            objects.push((format!("legacy/binaries/{name}"), bytes));
        }
    }
    objects.push((
        "legacy/source-id".into(),
        repository::sha256(image)?.to_vec(),
    ));
    Ok(Inventory {
        files: objects,
        registry: history,
    })
}

fn registry(registry: &Registry, binaries: &[(String, BinaryInfo, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut manifest = String::from("NOVA-LEGACY-REGISTRY 1\n");
    for entry in registry.entries() {
        let (_, _, bytes) = binaries
            .iter()
            .find(|(name, info, _)| name == entry.source() && *info == entry.binary)
            .ok_or_else(|| {
                format!(
                    "legacy registry source {} is missing or damaged",
                    entry.source()
                )
            })?;
        let package = Package::parse(bytes)?;
        if package.name() != entry.name()
            || package.version() != entry.version
            || package.dependencies() != entry.dependencies
        {
            return Err(format!(
                "legacy registry source {} does not match its manifest",
                entry.source()
            )
            .into());
        }
        write!(
            &mut manifest,
            "{} {} {} {} {:08x}",
            entry.name(),
            entry.version,
            entry.source(),
            entry.binary.bytes,
            entry.binary.checksum
        )?;
        for dependency in entry.dependencies.iter() {
            write!(
                &mut manifest,
                " {}={}",
                dependency.name(),
                dependency.minimum
            )?;
        }
        manifest.push('\n');
    }
    Ok(manifest.into_bytes())
}

fn verify<D: BlockDevice>(volume: &mut DataVolume<'_, D>, inventory: &Files) -> Result<()> {
    for path in DIRECTORIES {
        if storage_result(volume.lookup(path.split('/')))?.kind != Kind::Directory {
            return Err(format!("imported path {path} is not a directory").into());
        }
    }
    for (path, expected) in inventory {
        let node = storage_result(volume.lookup(path.split('/')))?;
        if node.kind != Kind::File || node.len != expected.len() {
            return Err(format!("imported file {path} has unexpected type or size").into());
        }
        let mut bytes = vec![0; expected.len()];
        if storage_result(volume.read_at(node.id, 0, &mut bytes))? != bytes.len()
            || bytes != *expected
        {
            return Err(format!("imported file {path} has different contents").into());
        }
    }
    Ok(())
}

struct Source<'a>(&'a [u8]);

impl BlockDevice for Source<'_> {
    fn read(&mut self, sector: u64) -> std::result::Result<Sector, BlockError> {
        let start = sector as usize * SECTOR_BYTES;
        self.0
            .get(start..start + SECTOR_BYTES)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(BlockError::Device)
    }

    fn write(&mut self, _: u64, _: &Sector) -> std::result::Result<(), BlockError> {
        Err(BlockError::Device)
    }
}

fn storage_result<T>(result: std::result::Result<T, impl Debug>) -> Result<T> {
    result.map_err(|error| format!("VFS disk: {error:?}").into())
}

#[cfg(test)]
#[path = "../../../tests/fixtures/load_066.rs"]
mod load_066;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_066_once_and_activates_current_and_previous_package_registries() -> Result<()> {
        let work = repository::Scratch::new()?;
        let bytes = load_066::sectors().into_flattened();
        let legacy = work.write("legacy.img", &bytes)?;
        let target = legacy.with_file_name("vfs.img");
        import_legacy(&legacy, &target, Format::Raw)?;
        let published = fs::read(&target)?;
        import_legacy(&legacy, &target, Format::Raw)?;
        assert_eq!(fs::read(&legacy)?, bytes);
        assert_eq!(fs::read(&target)?, published);

        let mut volume = open(&target)?;
        let mut packages = storage_result(Packages::open(&mut volume))?;
        let current = storage_result(packages.installed())?;
        let base = current.find("base").unwrap();
        let app = current.find("app").unwrap();
        assert_eq!(base.version.to_string(), "2.0.0");
        assert_eq!(app.version.to_string(), "1.2.3");
        assert!(current.satisfies(app.dependencies));
        assert!(remove_binary(&target, "base-v1.npkg").is_err());
        assert!(remove_binary(&target, "base-v2.npkg").is_err());

        damage_package_snapshot(&target)?;
        let mut volume = open(&target)?;
        let mut packages = storage_result(Packages::open(&mut volume))?;
        let restored = storage_result(packages.installed())?;
        assert_eq!(restored.find("base").unwrap().version.to_string(), "1.0.0");
        assert!(restored.satisfies(restored.find("app").unwrap().dependencies));
        Ok(())
    }

    #[test]
    fn migrates_a_version_one_volume_to_version_two() -> Result<()> {
        let work = repository::Scratch::new()?;
        let legacy = work.write("legacy.img", &load_066::sectors().into_flattened())?;
        let v1 = legacy.with_file_name("v1.img");
        import_legacy(&legacy, &v1, Format::Raw)?;
        let expected = tree(&mut open(&v1)?)?;
        for (name, format) in [("v2.img", Format::Raw), ("v2-gpt.img", Format::Gpt)] {
            let v2 = legacy.with_file_name(name);
            migrate(&v1, &v2, format, 8 * 1024 * 1024)?;
            let mut volume = open(&v2)?;
            assert_eq!(volume.format(), data_volume::Format::V2);
            assert_eq!(tree(&mut volume)?, expected);
            let mut packages = storage_result(Packages::open(&mut volume))?;
            let registry = storage_result(packages.installed())?;
            assert_eq!(registry.find("base").unwrap().version.to_string(), "2.0.0");
            assert!(migrate(&v1, &v2, format, 8 * 1024 * 1024).is_err());
        }
        let blank = legacy.with_file_name("blank.img");
        create_version(&blank, Format::Gpt, Version::V2(4 * 1024 * 1024))?;
        let (_, layout) = image(File::open(&blank)?)?;
        assert_eq!(layout.format, data_volume::Format::V2);
        assert_eq!(layout.extent.sectors(), 8192);
        assert_eq!(tree(&mut open(&blank)?)?.len(), 3);
        Ok(())
    }

    #[test]
    fn migrates_a_version_two_volume_with_owners_and_quotas() -> Result<()> {
        let work = repository::Scratch::new()?;
        let source = work.write("source.img", &[])?;
        fs::remove_file(&source)?;
        create_version(&source, Format::Raw, Version::V2(4 * 1024 * 1024))?;
        {
            let mut volume = open_writable(&source)?;
            let tenant = storage_result(volume.create_owned(0, "tenant", Kind::Directory, 101))?;
            let file = storage_result(volume.create_owned(tenant, "file", Kind::File, 101))?;
            storage_result(volume.write_at(file, 0, &[7; 70_000]))?;
            storage_result(volume.set_quota(101, 40, 100))?;
            storage_result(volume.set_record_limit(101, 9))?;
        }
        let expected = (tree(&mut open(&source)?)?, owners(&mut open(&source)?)?);
        let target = source.with_file_name("target.img");
        migrate(&source, &target, Format::Gpt, 8 * 1024 * 1024)?;
        let mut volume = open(&target)?;
        assert_eq!((tree(&mut volume)?, owners(&mut volume)?), expected);
        let quota = storage_result(volume.quota(101))?;
        assert_eq!(
            (
                quota.guarantee,
                quota.limit,
                quota.used,
                quota.records,
                quota.record_limit
            ),
            (40, 100, 18, 2, 9)
        );
        let DataVolume::V2(volume) = &mut volume else {
            panic!("a version-2 target");
        };
        assert_eq!(volume.revision(), v2::REVISION);
        storage_result(volume.check(|_, _| {}))?;
        Ok(())
    }

    #[test]
    fn rejects_damaged_sources_and_preserves_an_existing_destination() -> Result<()> {
        let work = repository::Scratch::new()?;
        let mut bytes = load_066::sectors().into_flattened();
        bytes[47 * SECTOR_BYTES] ^= 1;
        let legacy = work.write("corrupt.img", &bytes)?;
        let target = legacy.with_file_name("vfs.img");
        assert!(import_legacy(&legacy, &target, Format::Raw).is_err());
        assert!(!target.exists());
        assert_eq!(fs::read(&legacy)?, bytes);

        let correct = work.write("correct.img", &load_066::sectors().into_flattened())?;
        create(&target, Format::Raw)?;
        let original = fs::read(&target)?;
        assert!(import_legacy(&correct, &target, Format::Raw).is_err());
        assert_eq!(fs::read(&target)?, original);
        Ok(())
    }

    #[test]
    fn import_to_gpt_preserves_source_and_checks_layout_on_retry() -> Result<()> {
        let work = repository::Scratch::new()?;
        let source_bytes = load_066::sectors().into_flattened();
        let source = work.write("legacy.img", &source_bytes)?;
        let target = source.with_file_name("partitioned.img");
        import_legacy(&source, &target, Format::Gpt)?;
        let published = fs::read(&target)?;
        import_legacy(&source, &target, Format::Gpt)?;
        assert!(import_legacy(&source, &target, Format::Raw).is_err());
        assert_eq!(source_bytes, fs::read(&source)?);
        assert_eq!(published, fs::read(&target)?);
        let (disk, layout) = image(File::open(&target)?)?;
        assert_eq!(layout.extent.first(), GPT_START);
        assert_eq!(layout.tables, Some(gpt::Tables::Both));
        let mut volume = open_disk(disk, layout)?;
        let mut packages = storage_result(Packages::open(&mut volume))?;
        let registry = storage_result(packages.installed())?;
        let app = registry.find("app").unwrap();
        assert!(registry.satisfies(app.dependencies));
        Ok(())
    }
}
