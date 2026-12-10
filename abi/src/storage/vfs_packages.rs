use crate::{
    package::{Dependencies, Package},
    ramfs::valid_name,
};

use super::{
    binary::{BinaryInfo, MAX_BINARY_BYTES, MAX_BINARY_FILES},
    block::BlockDevice,
    checksum, checksum_extend,
    data::{self, Kind, Node},
    data_volume::DataVolume,
    files::FileError,
    installed::{DEPENDENCIES_SIZE, RECORD_SIZE, Registration, Registry, RepositoryPackage},
    volume,
};

pub const SYSTEM: &str = "system";
pub const PACKAGE_LIMIT: usize = 16;
pub const MAX_LIST_BYTES: usize = PACKAGE_LIMIT * (crate::package::MAX_NAME + 1 + 17 + 1) + 1;
const SOURCES: &str = "sources";
const REGISTRY: &str = "registry";
const RECORD_BYTES: usize = RECORD_SIZE + DEPENDENCIES_SIZE;
const SLOT_BYTES: usize = 2048;
const REGISTRY_BYTES: usize = 2 * SLOT_BYTES;
const MAGIC: &[u8; 8] = b"NOVA-VPK";
const _: () = assert!(24 + PACKAGE_LIMIT * RECORD_BYTES <= SLOT_BYTES - 4);

pub type Installed = Registry<PACKAGE_LIMIT>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Data(data::Error),
    Package(volume::Error),
}

impl From<data::Error> for Error {
    fn from(error: data::Error) -> Self {
        Self::Data(error)
    }
}

impl From<volume::Error> for Error {
    fn from(error: volume::Error) -> Self {
        Self::Package(error)
    }
}

impl From<FileError> for Error {
    fn from(error: FileError) -> Self {
        Self::Package(volume::Error::File(error))
    }
}

pub fn expand(legacy: &Registry) -> Installed {
    let mut registry = Installed::new();
    for &entry in legacy.entries() {
        registry
            .install(entry)
            .expect("legacy registry fits in VFS registry");
    }
    registry
}

pub fn initialize<D: BlockDevice>(volume: &mut DataVolume<'_, D>) -> Result<(), Error> {
    let system = volume.create(0, SYSTEM, Kind::Directory)?;
    volume.create(system, SOURCES, Kind::Directory)?;
    let registry = volume.create(system, REGISTRY, Kind::File)?;
    volume.write_at(registry, 0, &[0; REGISTRY_BYTES])?;
    Ok(())
}

pub struct Packages<'a, 'b, D> {
    volume: &'a mut DataVolume<'b, D>,
    registry: u64,
    sources: u64,
    source_open: &'a dyn Fn(u64) -> bool,
}

struct Publication {
    slot: usize,
    generation: u64,
    retired: [u64; PACKAGE_LIMIT],
    count: usize,
}

#[derive(Clone, Copy)]
enum Stage {
    Reuse,
    Create,
    Resume(u64),
}

impl<'a, 'b, D: BlockDevice> Packages<'a, 'b, D> {
    pub fn open(volume: &'a mut DataVolume<'b, D>) -> Result<Self, Error> {
        let registry = volume.lookup([SYSTEM, REGISTRY])?;
        let sources = volume.lookup([SYSTEM, SOURCES])?;
        if registry.kind != Kind::File
            || registry.len != REGISTRY_BYTES
            || sources.kind != Kind::Directory
        {
            return Err(data::Error::Invalid.into());
        }
        Ok(Self {
            volume,
            registry: registry.id,
            sources: sources.id,
            source_open: &|_| false,
        })
    }

    pub fn with_source_guard(mut self, source_open: &'a dyn Fn(u64) -> bool) -> Self {
        self.source_open = source_open;
        self
    }

    pub fn installed(&mut self) -> Result<Installed, Error> {
        self.snapshot().map(|(_, registry)| registry)
    }

    pub fn read_binary(
        &mut self,
        name: &str,
        scratch: &mut [u8; MAX_BINARY_BYTES],
    ) -> Result<BinaryInfo, Error> {
        let node = self.source(name)?;
        let bytes = &mut scratch[..node.len];
        if self.volume.read_at(node.id, 0, bytes)? != bytes.len() {
            return Err(data::Error::Invalid.into());
        }
        Ok(BinaryInfo {
            bytes: node.len,
            checksum: checksum(bytes),
        })
    }

    pub fn binary_info(&mut self, name: &str) -> Result<BinaryInfo, Error> {
        let node = self.source(name)?;
        self.source_info(node)
    }

    fn source_info(&mut self, node: Node) -> Result<BinaryInfo, Error> {
        let mut workspace = [0; 4096];
        let mut offset = 0;
        let mut hash = checksum(&[]);
        while offset < node.len {
            let count = self
                .volume
                .read_at(node.id, offset as u64, &mut workspace)?;
            if count == 0 {
                return Err(data::Error::Invalid.into());
            }
            hash = checksum_extend(hash, &workspace[..count]);
            offset += count;
        }
        Ok(BinaryInfo {
            bytes: node.len,
            checksum: hash,
        })
    }

    /// The source filename is immutable once populated. Reuse is allowed for
    /// identical bytes, including a retry after an interrupted registry write.
    pub fn store(&mut self, name: &str, bytes: &[u8]) -> Result<BinaryInfo, Error> {
        let stage = self.stage_destination(name, bytes)?;
        self.write_stage(stage, name, bytes)?;
        Ok(BinaryInfo {
            bytes: bytes.len(),
            checksum: checksum(bytes),
        })
    }

    pub fn register(&mut self, entry: Registration, update: bool) -> Result<(), Error> {
        let (previous, mut registry) = self.snapshot()?;
        if update {
            registry.update(entry)?;
        } else {
            registry.install(entry)?;
        }
        let publication = self.prepare_publication(previous, &registry)?;
        self.publish(publication, &registry)
    }

    pub fn remove(&mut self, name: &str) -> Result<(), Error> {
        let (previous, mut registry) = self.snapshot()?;
        registry.remove(name)?;
        let publication = self.prepare_publication(previous, &registry)?;
        self.publish(publication, &registry)
    }

    pub fn remove_source(&mut self, name: &str) -> Result<(), Error> {
        // Both complete generations stay executable until superseded.
        for slot in 0..2 {
            if let Some((_, registry)) = self.read_snapshot(slot)?
                && registry.entries().any(|entry| entry.source() == name)
            {
                return Err(volume::Error::BinaryInUse.into());
            }
        }
        let node = self.named_source(name)?;
        Ok(self.volume.remove(node.id)?)
    }

    pub fn import(&mut self, current: &Registry, previous: Option<&Registry>) -> Result<(), Error> {
        if self.snapshot()?.0.is_some() {
            return Err(data::Error::Exists.into());
        }
        let current = expand(current);
        let mut bytes = [0; REGISTRY_BYTES];
        if let Some(previous) = previous {
            let previous = expand(previous);
            self.verify_sources(&previous)?;
            bytes[..SLOT_BYTES].copy_from_slice(&encode(1, &previous));
        }
        self.verify_sources(&current)?;
        bytes[SLOT_BYTES..].copy_from_slice(&encode(2, &current));
        self.volume.write_at(self.registry, 0, &bytes)?;
        Ok(())
    }

    pub fn install_repository(&mut self, packages: &[RepositoryPackage<'_>]) -> Result<(), Error> {
        if !(1..=MAX_BINARY_FILES).contains(&packages.len()) {
            return Err(FileError::Full.into());
        }
        let (previous, mut registry) = self.snapshot()?;
        let mut stages = [Stage::Reuse; MAX_BINARY_FILES];
        let mut names = [""; MAX_BINARY_FILES];
        let mut free_nodes = 0;
        // A registry slot update writes four sectors and its sector map.
        let mut blocks = self.volume.blocks_for_file(SLOT_BYTES);
        for (index, package) in packages.iter().enumerate() {
            let manifest = Package::parse(package.bytes).map_err(|_| volume::Error::Invalid)?;
            if names[..index].contains(&manifest.name())
                || packages[..index]
                    .iter()
                    .any(|other| other.source == package.source)
            {
                return Err(FileError::Exists.into());
            }
            names[index] = manifest.name();
            let mut entry = Registration::new(
                manifest.name(),
                package.source,
                manifest.version(),
                BinaryInfo {
                    bytes: package.bytes.len(),
                    checksum: checksum(package.bytes),
                },
            )?;
            entry.dependencies = manifest.dependencies();
            if registry.find(entry.name()).is_some() {
                registry.update(entry)?;
            } else {
                registry.install(entry)?;
            }
            stages[index] = self.stage_destination(package.source, package.bytes)?;
            if !matches!(stages[index], Stage::Reuse) {
                blocks += self.volume.blocks_for_file(package.bytes.len());
                free_nodes += usize::from(matches!(stages[index], Stage::Create));
            }
        }
        let publication = self.prepare_publication(previous, &registry)?;
        if self.volume.free_blocks() < blocks || self.volume.free_nodes() < free_nodes {
            return Err(FileError::Full.into());
        }
        for (package, stage) in packages.iter().zip(stages) {
            self.write_stage(stage, package.source, package.bytes)?;
        }
        self.publish(publication, &registry)
    }

    fn source(&mut self, name: &str) -> Result<Node, Error> {
        let node = self.named_source(name)?;
        if node.len == 0 {
            return Err(FileError::Missing.into());
        }
        Ok(node)
    }

    fn named_source(&mut self, name: &str) -> Result<Node, Error> {
        if !valid_name(name) {
            return Err(FileError::InvalidName.into());
        }
        let node = self
            .volume
            .lookup([SYSTEM, SOURCES, name])
            .map_err(|error| match error {
                data::Error::NotFound => Error::Package(volume::Error::File(FileError::Missing)),
                other => other.into(),
            })?;
        if node.kind != Kind::File || node.len > MAX_BINARY_BYTES {
            return Err(data::Error::Invalid.into());
        }
        Ok(node)
    }

    fn write_stage(&mut self, stage: Stage, name: &str, bytes: &[u8]) -> Result<(), Error> {
        let node = match stage {
            Stage::Reuse => return Ok(()),
            Stage::Resume(id) => id,
            Stage::Create => self.volume.create(self.sources, name, Kind::File)?,
        };
        self.volume.write_at(node, 0, bytes)?;
        Ok(())
    }

    fn stage_destination(&mut self, name: &str, bytes: &[u8]) -> Result<Stage, Error> {
        if !(1..=MAX_BINARY_BYTES).contains(&bytes.len()) {
            return Err(FileError::TooLong.into());
        }
        let node = match self.named_source(name) {
            Ok(node) => node,
            Err(Error::Package(volume::Error::File(FileError::Missing))) => {
                return Ok(Stage::Create);
            }
            Err(error) => return Err(error),
        };
        if node.len == 0 {
            return Ok(Stage::Resume(node.id));
        }
        if node.len != bytes.len() {
            return Err(FileError::Exists.into());
        }
        let mut workspace = [0; 4096];
        for (index, expected) in bytes.chunks(workspace.len()).enumerate() {
            let offset = index * workspace.len();
            let actual = &mut workspace[..expected.len()];
            if self.volume.read_at(node.id, offset as u64, actual)? != actual.len()
                || actual != expected
            {
                return Err(FileError::Exists.into());
            }
        }
        Ok(Stage::Reuse)
    }

    fn snapshot(&mut self) -> Result<(Option<(usize, u64)>, Installed), Error> {
        let first = self.read_snapshot(0);
        let second = self.read_snapshot(1);
        let mut valid = [snapshot_result(first)?, snapshot_result(second)?];
        let order = if generation(&valid[0]) >= generation(&valid[1]) {
            [0, 1]
        } else {
            [1, 0]
        };
        // Only a registry that was never published is empty. A blank slot next
        // to a rejected generation means corruption, not "nothing installed".
        let virgin = valid.iter().all(|(blank, _)| *blank);
        for slot in order {
            if let Some((generation, registry)) = valid[slot].1.take() {
                match self.verify_sources(&registry) {
                    Ok(()) => return Ok((Some((slot, generation)), registry)),
                    Err(Error::Data(data::Error::Invalid)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        if virgin {
            return Ok((None, Installed::new()));
        }
        Err(data::Error::Invalid.into())
    }

    fn read_snapshot(&mut self, slot: usize) -> Result<Option<(u64, Installed)>, Error> {
        let mut bytes = [0; SLOT_BYTES];
        if self
            .volume
            .read_at(self.registry, (slot * SLOT_BYTES) as u64, &mut bytes)?
            != SLOT_BYTES
        {
            return Err(data::Error::Invalid.into());
        }
        if bytes == [0; SLOT_BYTES] {
            Ok(None)
        } else {
            decode(&bytes).map(Some).ok_or(data::Error::Invalid.into())
        }
    }

    fn verify_sources(&mut self, registry: &Installed) -> Result<(), Error> {
        for entry in registry.entries() {
            match self.binary_info(entry.source()) {
                Ok(info) if info == entry.binary => {}
                Ok(_) | Err(Error::Package(volume::Error::File(FileError::Missing))) => {
                    return Err(data::Error::Invalid.into());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn prepare_publication(
        &mut self,
        previous: Option<(usize, u64)>,
        registry: &Installed,
    ) -> Result<Publication, Error> {
        registry.validate()?;
        let (slot, generation) = match previous {
            Some((slot, generation)) => (
                1 - slot,
                generation.checked_add(1).ok_or(data::Error::Invalid)?,
            ),
            None => (0, 1),
        };
        let mut publication = Publication {
            slot,
            generation,
            retired: [0; PACKAGE_LIMIT],
            count: 0,
        };
        if let Some((_, displaced)) = snapshot_result(self.read_snapshot(slot))?.1 {
            let (_, retained) = self.read_snapshot(1 - slot)?.ok_or(data::Error::Invalid)?;
            for entry in displaced.entries() {
                let name = entry.source();
                if registry
                    .entries()
                    .chain(retained.entries())
                    .any(|live| live.source() == name)
                {
                    continue;
                }
                if let Some(id) = self.retired_source(entry)?
                    && !publication.retired[..publication.count].contains(&id)
                {
                    if (self.source_open)(id) {
                        return Err(volume::Error::BinaryInUse.into());
                    }
                    publication.retired[publication.count] = id;
                    publication.count += 1;
                }
            }
        }
        Ok(publication)
    }

    fn retired_source(&mut self, entry: &Registration) -> Result<Option<u64>, Error> {
        let node = match self.source(entry.source()) {
            Ok(node) if node.len == entry.binary.bytes => node,
            Ok(_)
            | Err(Error::Data(data::Error::Invalid))
            | Err(Error::Package(volume::Error::File(FileError::Missing))) => return Ok(None),
            Err(error) => return Err(error),
        };
        match self.source_info(node) {
            Ok(info) => Ok((info == entry.binary).then_some(node.id)),
            Err(Error::Data(data::Error::Invalid)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn publish(&mut self, publication: Publication, registry: &Installed) -> Result<(), Error> {
        self.volume.write_and_remove(
            self.registry,
            (publication.slot * SLOT_BYTES) as u64,
            &encode(publication.generation, registry),
            &publication.retired[..publication.count],
        )?;
        Ok(())
    }
}

type Candidate = (bool, Option<(u64, Installed)>);

fn snapshot_result(result: Result<Option<(u64, Installed)>, Error>) -> Result<Candidate, Error> {
    match result {
        Ok(snapshot) => Ok((snapshot.is_none(), snapshot)),
        Err(Error::Data(data::Error::Invalid)) => Ok((false, None)),
        Err(other) => Err(other),
    }
}

fn generation(candidate: &Candidate) -> u64 {
    candidate
        .1
        .as_ref()
        .map_or(0, |(generation, _)| *generation)
}

fn encode(generation: u64, registry: &Installed) -> [u8; SLOT_BYTES] {
    let mut bytes = [0; SLOT_BYTES];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..16].copy_from_slice(&generation.to_le_bytes());
    bytes[16] = registry.entries().count() as u8;
    for (entry, output) in registry
        .entries()
        .zip(bytes[24..].as_chunks_mut::<RECORD_BYTES>().0)
    {
        let (record, dependencies) = output.split_at_mut(RECORD_SIZE);
        entry.encode(record.try_into().unwrap());
        dependencies[0] = entry.dependencies.iter().count() as u8;
        for (dependency, target) in entry.dependencies.iter().zip(
            dependencies[1..]
                .as_chunks_mut::<{ crate::package::DEPENDENCY_BYTES }>()
                .0,
        ) {
            *target = dependency.encode();
        }
    }
    let hash = checksum(&bytes[..SLOT_BYTES - 4]);
    bytes[SLOT_BYTES - 4..].copy_from_slice(&hash.to_le_bytes());
    bytes
}

fn decode(bytes: &[u8; SLOT_BYTES]) -> Option<(u64, Installed)> {
    let generation = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let count = usize::from(bytes[16]);
    if !bytes.starts_with(MAGIC)
        || generation == 0
        || count > PACKAGE_LIMIT
        || checksum(&bytes[..SLOT_BYTES - 4]).to_le_bytes() != bytes[SLOT_BYTES - 4..]
    {
        return None;
    }
    let mut registry = Installed::new();
    for record in &bytes[24..].as_chunks::<RECORD_BYTES>().0[..count] {
        let (record, dependencies) = record.split_at(RECORD_SIZE);
        let mut entry = Registration::decode(record.try_into().ok()?)?;
        entry.dependencies = Dependencies::decode(
            entry.name(),
            usize::from(dependencies[0]),
            &dependencies[1..],
        )
        .ok()?;
        registry.install(entry).ok()?;
    }
    registry.validate().ok()?;
    (encode(generation, &registry) == *bytes).then_some((generation, registry))
}
