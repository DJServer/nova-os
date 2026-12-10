use crate::{
    package::{
        DEPENDENCY_BYTES, Dependencies, MAX_DEPENDENCIES, MAX_NAME, Package, Version, valid_name,
    },
    ramfs::{MAX_NAME as MAX_SOURCE, valid_name as valid_source},
};

use super::{
    DISK_BYTES, SECTOR_BYTES, Sector,
    binary::{BinaryInfo, END_SECTOR, MAX_BINARY_BYTES, MAX_BINARY_FILES},
    block::BlockDevice,
    checksum,
    files::FileError,
    latest_record, record_generation, record_sector, seal,
    volume::{Error, Volume, next_generation},
};

pub const REGISTRY_SECTORS: [u32; 2] = [END_SECTOR, END_SECTOR + 1];
pub const MAX_LIST_BYTES: usize = MAX_BINARY_FILES * (MAX_NAME + 1 + 17 + 1) + 1;
const MAGIC: &[u8; 8] = b"NOVA-PKG";
const DEPENDENCY_MAGIC: &[u8; 8] = b"NOVA-PR2";
pub(super) const RECORD_SIZE: usize = 16 + MAX_NAME + MAX_SOURCE;
const DEPENDENCIES_START: usize = 17 + MAX_BINARY_FILES * RECORD_SIZE;
pub(super) const DEPENDENCIES_SIZE: usize = 1 + MAX_DEPENDENCIES * DEPENDENCY_BYTES;
const _: () =
    assert!(DEPENDENCIES_START + MAX_BINARY_FILES * DEPENDENCIES_SIZE <= SECTOR_BYTES - 4);
const _: () = assert!((REGISTRY_SECTORS[1] as u64 + 1) * SECTOR_BYTES as u64 <= DISK_BYTES);

#[derive(Clone, Copy)]
pub struct Registration {
    name: [u8; MAX_NAME],
    source: [u8; MAX_SOURCE],
    name_len: u8,
    source_len: u8,
    pub version: Version,
    pub binary: BinaryInfo,
    pub dependencies: Dependencies,
}

impl Registration {
    pub fn new(
        name: &str,
        source: &str,
        version: Version,
        binary: BinaryInfo,
    ) -> Result<Self, FileError> {
        if !valid_name(name) || !valid_source(source) || !source.ends_with(".npkg") {
            return Err(FileError::InvalidName);
        }
        if !(1..=MAX_BINARY_BYTES).contains(&binary.bytes) {
            return Err(FileError::TooLong);
        }
        let mut entry = Self {
            name: [0; MAX_NAME],
            source: [0; MAX_SOURCE],
            name_len: name.len() as u8,
            source_len: source.len() as u8,
            version,
            binary,
            dependencies: Dependencies::default(),
        };
        entry.name[..name.len()].copy_from_slice(name.as_bytes());
        entry.source[..source.len()].copy_from_slice(source.as_bytes());
        Ok(entry)
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.name_len)]).expect("validated name")
    }

    pub fn source(&self) -> &str {
        core::str::from_utf8(&self.source[..usize::from(self.source_len)])
            .expect("validated source")
    }

    pub(super) fn encode(self, bytes: &mut [u8; RECORD_SIZE]) {
        bytes[0] = self.name_len;
        bytes[1] = self.source_len;
        bytes[2..4].copy_from_slice(&self.version.0.to_le_bytes());
        bytes[4..6].copy_from_slice(&self.version.1.to_le_bytes());
        bytes[6..8].copy_from_slice(&self.version.2.to_le_bytes());
        bytes[8..12].copy_from_slice(&(self.binary.bytes as u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&self.binary.checksum.to_le_bytes());
        bytes[16..16 + MAX_NAME].copy_from_slice(&self.name);
        bytes[16 + MAX_NAME..].copy_from_slice(&self.source);
    }

    pub(super) fn decode(bytes: &[u8; RECORD_SIZE]) -> Option<Self> {
        let (name, source) = bytes[16..].split_at(MAX_NAME);
        let text = |slice| core::str::from_utf8(slice).ok();
        Self::new(
            text(name.get(..usize::from(bytes[0]))?)?,
            text(source.get(..usize::from(bytes[1]))?)?,
            Version(
                u16::from_le_bytes(bytes[2..4].try_into().ok()?),
                u16::from_le_bytes(bytes[4..6].try_into().ok()?),
                u16::from_le_bytes(bytes[6..8].try_into().ok()?),
            ),
            BinaryInfo {
                bytes: usize::try_from(u32::from_le_bytes(bytes[8..12].try_into().ok()?)).ok()?,
                checksum: u32::from_le_bytes(bytes[12..16].try_into().ok()?),
            },
        )
        .ok()
    }
}

pub struct RepositoryPackage<'a> {
    pub source: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Clone)]
pub struct Registry<const LIMIT: usize = MAX_BINARY_FILES> {
    entries: [Option<Registration>; LIMIT],
}

impl<const LIMIT: usize> Registry<LIMIT> {
    pub(super) const fn new() -> Self {
        assert!(LIMIT > 0 && LIMIT <= u32::BITS as usize);
        Self {
            entries: [None; LIMIT],
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = &Registration> {
        self.entries.iter().flatten()
    }

    pub fn find(&self, name: &str) -> Option<&Registration> {
        self.entries().find(|entry| entry.name() == name)
    }

    pub fn satisfies(&self, dependencies: Dependencies) -> bool {
        dependencies.iter().all(|dependency| {
            self.find(dependency.name())
                .is_some_and(|entry| entry.version >= dependency.minimum)
        })
    }

    pub(super) fn validate(&self) -> Result<(), Error> {
        let mut edges = [0_u32; LIMIT];
        for (index, entry) in self.entries().enumerate() {
            for dependency in entry.dependencies.iter() {
                let target = self
                    .entries()
                    .position(|candidate| {
                        candidate.name() == dependency.name()
                            && candidate.version >= dependency.minimum
                    })
                    .ok_or(Error::PackageDependencyUnsatisfied)?;
                edges[index] |= 1 << target;
            }
        }
        for index in 0..LIMIT {
            let outgoing = edges[index];
            for edge in &mut edges {
                if *edge & (1 << index) != 0 {
                    *edge |= outgoing;
                }
            }
        }
        if edges
            .iter()
            .enumerate()
            .any(|(index, edge)| edge & (1 << index) != 0)
        {
            return Err(Error::PackageDependencyCycle);
        }
        Ok(())
    }

    pub fn install(&mut self, entry: Registration) -> Result<(), FileError> {
        if self.find(entry.name()).is_some() {
            return Err(FileError::Exists);
        }
        *self
            .entries
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(FileError::Full)? = Some(entry);
        Ok(())
    }

    pub(super) fn update(&mut self, entry: Registration) -> Result<(), Error> {
        let current = self
            .entries
            .iter_mut()
            .flatten()
            .find(|current| current.name() == entry.name())
            .ok_or(Error::PackageNotInstalled)?;
        if entry.version <= current.version {
            return Err(Error::PackageVersionNotNewer);
        }
        if entry.source() == current.source() {
            return Err(Error::BinaryInUse);
        }
        *current = entry;
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<(), FileError> {
        if !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        let index = self
            .entries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|entry| entry.name() == name))
            .ok_or(FileError::Missing)?;
        self.entries.copy_within(index + 1.., index);
        self.entries[LIMIT - 1] = None;
        Ok(())
    }
}

impl Registry {
    fn encode(&self, generation: u64) -> Sector {
        let has_dependencies = self
            .entries()
            .any(|entry| entry.dependencies.iter().next().is_some());
        let mut sector = record_sector(
            if has_dependencies {
                DEPENDENCY_MAGIC
            } else {
                MAGIC
            },
            generation,
        );
        sector[16] = self.entries().count() as u8;
        for (entry, bytes) in self
            .entries()
            .zip(sector[17..].as_chunks_mut::<RECORD_SIZE>().0)
        {
            entry.encode(bytes);
        }
        for (entry, output) in self.entries().zip(
            sector[DEPENDENCIES_START..]
                .as_chunks_mut::<DEPENDENCIES_SIZE>()
                .0,
        ) {
            output[0] = entry.dependencies.iter().count() as u8;
            for (dependency, record) in entry
                .dependencies
                .iter()
                .zip(output[1..].as_chunks_mut::<DEPENDENCY_BYTES>().0)
            {
                *record = dependency.encode();
            }
        }
        seal(sector)
    }

    fn decode(sector: &Sector) -> Option<(u64, Self)> {
        let dependent = sector.starts_with(DEPENDENCY_MAGIC);
        let generation =
            record_generation(sector, if dependent { DEPENDENCY_MAGIC } else { MAGIC })?;
        let count = usize::from(sector[16]);
        if count > MAX_BINARY_FILES {
            return None;
        }
        let mut registry = Self::new();
        for (index, bytes) in sector[17..].as_chunks::<RECORD_SIZE>().0[..count]
            .iter()
            .enumerate()
        {
            let mut entry = Registration::decode(bytes)?;
            if dependent {
                let record = &sector[DEPENDENCIES_START..]
                    .as_chunks::<DEPENDENCIES_SIZE>()
                    .0[index];
                entry.dependencies =
                    Dependencies::decode(entry.name(), usize::from(record[0]), &record[1..])
                        .ok()?;
            }
            registry.install(entry).ok()?;
        }
        registry.validate().ok()?;
        Some((generation, registry))
    }
}

impl<D: BlockDevice> Volume<D> {
    pub fn installed_packages(&mut self) -> Result<Registry, Error> {
        self.open_registry().map(|(_, registry)| registry)
    }

    /// Return the selected legacy registry and its checksum-valid predecessor.
    /// The caller verifies all executable sources against the returned metadata.
    pub fn registry_history(&mut self) -> Result<(Registry, Option<Registry>), Error> {
        let sectors = self.read_registry_sectors()?;
        let (active, registry) = select_registry(&sectors)?;
        let previous = active
            .and_then(|(slot, _)| Registry::decode(&sectors[1 - slot]))
            .map(|(_, registry)| registry);
        Ok((registry, previous))
    }

    pub fn update_packages(
        &mut self,
        change: impl FnOnce(&mut Registry) -> Result<(), FileError>,
    ) -> Result<(), Error> {
        let (previous, mut registry) = self.open_registry()?;
        change(&mut registry).map_err(Error::File)?;
        self.commit_registry(previous, &registry)
    }

    pub fn update_package(&mut self, entry: Registration) -> Result<(), Error> {
        let (previous, mut registry) = self.open_registry()?;
        registry.update(entry)?;
        self.commit_registry(previous, &registry)
    }

    /// Publish a complete resolved set in one registry write. A disk failure
    /// may leave verified sources available for the same transaction to retry.
    pub fn install_repository(&mut self, packages: &[RepositoryPackage<'_>]) -> Result<(), Error> {
        if !(1..=MAX_BINARY_FILES).contains(&packages.len()) {
            return Err(Error::File(FileError::Full));
        }
        let (previous, mut registry) = self.open_registry()?;
        let mut new_sources = [false; MAX_BINARY_FILES];
        let mut names = [""; MAX_BINARY_FILES];
        for (index, package) in packages.iter().enumerate() {
            let native = Package::parse(package.bytes).map_err(|_| Error::Invalid)?;
            if names[..index].contains(&native.name())
                || packages[..index]
                    .iter()
                    .any(|other| other.source == package.source)
            {
                return Err(Error::File(FileError::Exists));
            }
            names[index] = native.name();
            let info = BinaryInfo {
                bytes: package.bytes.len(),
                checksum: checksum(package.bytes),
            };
            let mut entry =
                Registration::new(native.name(), package.source, native.version(), info)
                    .map_err(Error::File)?;
            entry.dependencies = native.dependencies();
            if registry.find(entry.name()).is_some() {
                registry.update(entry)?;
            } else {
                registry.install(entry).map_err(Error::File)?;
            }
            new_sources[index] = match self.open_binary(package.source) {
                Ok(mut file) => {
                    if file.info() != info {
                        return Err(Error::File(FileError::Exists));
                    }
                    let mut block = [0; SECTOR_BYTES];
                    for (index, expected) in package.bytes.chunks(SECTOR_BYTES).enumerate() {
                        let bytes = &mut block[..expected.len()];
                        if file.read_at((index * SECTOR_BYTES) as u64, bytes)? != bytes.len()
                            || bytes != expected
                        {
                            return Err(Error::File(FileError::Exists));
                        }
                    }
                    false
                }
                Err(Error::File(FileError::Missing)) => true,
                Err(error) => return Err(error),
            };
        }
        registry.validate()?;
        if new_sources.iter().filter(|is_new| **is_new).count() > self.vacant_binary_slots()? {
            return Err(Error::File(FileError::Full));
        }
        for (package, is_new) in packages.iter().zip(new_sources) {
            if is_new {
                self.store_binary(package.source, package.bytes)?;
            }
        }
        self.commit_registry(previous, &registry)
    }

    pub(super) fn package_source_in_use(&mut self, source: &str) -> Result<bool, Error> {
        let sectors = self.read_registry_sectors()?;
        let (active, registry) = select_registry(&sectors)?;
        if registry.entries().any(|entry| entry.source() == source) {
            return Ok(true);
        }
        // A retained update can roll back to the previous executable. Packages
        // removed from the active registry release their staged sources.
        Ok(active
            .and_then(|(slot, _)| Registry::decode(&sectors[1 - slot]))
            .is_some_and(|(_, previous)| {
                previous
                    .entries()
                    .any(|entry| entry.source() == source && registry.find(entry.name()).is_some())
            }))
    }

    fn commit_registry(
        &mut self,
        previous: Option<(usize, u64)>,
        registry: &Registry,
    ) -> Result<(), Error> {
        registry.validate()?;
        let (target, generation) = match previous {
            Some((index, generation)) => (1 - index, next_generation(generation)?),
            None => (0, 1),
        };
        self.disk.write(
            u64::from(REGISTRY_SECTORS[target]),
            &registry.encode(generation),
        )?;
        Ok(())
    }

    fn read_registry_sectors(&mut self) -> Result<[Sector; 2], Error> {
        Ok([
            self.disk.read(u64::from(REGISTRY_SECTORS[0]))?,
            self.disk.read(u64::from(REGISTRY_SECTORS[1]))?,
        ])
    }

    fn open_registry(&mut self) -> Result<(Option<(usize, u64)>, Registry), Error> {
        select_registry(&self.read_registry_sectors()?)
    }
}

fn select_registry(sectors: &[Sector; 2]) -> Result<(Option<(usize, u64)>, Registry), Error> {
    match latest_record(sectors, Registry::decode) {
        Ok(Some((index, generation, registry))) => Ok((Some((index, generation)), registry)),
        Ok(None) => Ok((None, Registry::new())),
        // The first write always targets slot zero. An uninitialized
        // second slot can therefore recover the original empty registry.
        Err(_) if sectors[1] == [0; SECTOR_BYTES] => Ok((None, Registry::new())),
        Err(_) => Err(Error::Invalid),
    }
}
