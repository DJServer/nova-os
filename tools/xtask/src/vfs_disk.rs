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
        data::{self, IMAGE_BYTES, Kind, Volume},
        gpt::{self, Guid, Partition},
        installed::Registry,
        media::{self, VOLUME_SECTORS},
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

pub const GPT_SECTORS: u64 = 20 * 1024 * 1024 / SECTOR_BYTES as u64;
pub const GPT_START: u64 = 2048;
type HostDisk = Slice<DiskFile>;

pub fn create(path: &Path, format: Format) -> Result<()> {
    let path = storage::disk_path(path)?;
    let _lock = storage::lock_disk(&path)?;
    build(&path, format, |_| Ok(()), |_| Ok(()))?;
    println!("Created VFS volume {}", path.display());
    Ok(())
}

pub fn open(path: &Path) -> Result<Volume<HostDisk>> {
    let (disk, _) = image(File::open(path)?)?;
    storage_result(Volume::open(disk))
}

pub fn recognized_image(path: &Path) -> Result<bool> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let first = storage_result(DiskFile(file).read(0))?;
    Ok(data::is_header(&first) || gpt::has_protective_entry(&first))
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

pub fn remove_binary(path: &Path, name: &str) -> Result<()> {
    with_packages(path, |packages| {
        storage_result(packages.remove_source(name))
    })
}

pub fn damage_package_snapshot(path: &Path) -> Result<()> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let (disk, _) = image(file)?;
    let mut volume = storage_result(Volume::open(disk))?;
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
    operation: impl FnOnce(&mut Packages<'_, HostDisk>) -> Result<T>,
) -> Result<T> {
    let path = storage::disk_path(path)?;
    let _lock = storage::lock_disk(&path)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let (disk, _) = image(file)?;
    let mut volume = storage_result(Volume::open(disk))?;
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
        verify(&mut storage_result(Volume::open(disk))?, &inventory.files)?;
        println!("Existing import verified at {}", target.display());
        return Ok(());
    }
    build(
        &target,
        format,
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
    populate: impl FnOnce(&mut Volume<HostDisk>) -> Result<()>,
    verify: impl FnOnce(&mut Volume<HostDisk>) -> Result<()>,
) -> Result<()> {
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
            file.set_len(IMAGE_BYTES)?;
            Extent::new(0, VOLUME_SECTORS - 1, VOLUME_SECTORS)
                .expect("the raw volume is addressable")
        }
        Format::Gpt => {
            file.set_len(GPT_SECTORS * SECTOR_BYTES as u64)?;
            let extent = Extent::new(GPT_START, GPT_START + VOLUME_SECTORS - 1, GPT_SECTORS)
                .expect("the GPT volume is addressable");
            let mut random = File::open("/dev/urandom")?;
            let disk_id = guid(&mut random)?;
            let partition = Partition {
                id: guid(&mut random)?,
                kind: gpt::DATA_TYPE,
                extent,
            };
            storage_result(gpt::format(&mut disk, GPT_SECTORS, disk_id, &[partition]))?;
            extent
        }
    };
    let mut volume = storage_result(Volume::format(Slice::new(disk, extent)))?;
    storage_result(vfs_packages::initialize(&mut volume))?;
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

fn destination<'a, D: BlockDevice>(volume: &Volume<D>, path: &'a str) -> Result<(u64, &'a str)> {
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
                let info = file.info();
                let mut bytes = vec![0; info.bytes];
                if storage_result(file.read_at(0, &mut bytes))? != info.bytes {
                    return Err(format!("truncated legacy binary {name}").into());
                }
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

fn verify<D: BlockDevice>(volume: &mut Volume<D>, inventory: &Files) -> Result<()> {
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
    fn read(&mut self, sector: u32) -> std::result::Result<Sector, BlockError> {
        let start = sector as usize * SECTOR_BYTES;
        self.0
            .get(start..start + SECTOR_BYTES)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(BlockError::Device)
    }

    fn write(&mut self, _: u32, _: &Sector) -> std::result::Result<(), BlockError> {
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
        assert_eq!(layout.extent.first(), GPT_START as u32);
        assert_eq!(layout.tables, Some(gpt::Tables::Both));
        let mut volume = storage_result(Volume::open(disk))?;
        let mut packages = storage_result(Packages::open(&mut volume))?;
        let registry = storage_result(packages.installed())?;
        let app = registry.find("app").unwrap();
        assert!(registry.satisfies(app.dependencies));
        Ok(())
    }
}
