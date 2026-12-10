use super::{
    MAX_TEXT, RECORD_SECTORS, SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    catalog::{CATALOG_SECTORS, Catalog, PAYLOAD_SECTORS, Payload},
    encode,
    files::{
        DIRECTORY_SECTORS, DirectorySnapshot, FileError, LEGACY_DIRECTORY_SECTORS, SavedDirectory,
        latest_directory,
    },
    header, latest,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Block(BlockError),
    Invalid,
    Empty,
    InvalidNote,
    BinaryInUse,
    PackageNotInstalled,
    PackageVersionNotNewer,
    PackageDependencyUnsatisfied,
    PackageDependencyCycle,
    File(FileError),
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

pub struct Volume<D> {
    pub(super) disk: D,
}

#[derive(Clone, Copy)]
enum Snapshot {
    Empty,
    Legacy(u64),
    Current(usize, u64),
}

impl<D: BlockDevice> Volume<D> {
    pub fn open(mut disk: D) -> Result<Self, Error> {
        if disk.read(0)? != header() {
            return Err(Error::Invalid);
        }
        Ok(Self { disk })
    }

    pub fn read_note<'a>(&mut self, buffer: &'a mut [u8; MAX_TEXT]) -> Result<&'a [u8], Error> {
        let sectors = self.read_sectors(RECORD_SECTORS)?;
        let (_, record) = latest(&sectors)
            .map_err(|_| Error::Invalid)?
            .ok_or(Error::Empty)?;
        buffer[..record.text.len()].copy_from_slice(record.text);
        Ok(&buffer[..record.text.len()])
    }

    pub fn write_note(&mut self, text: &[u8]) -> Result<(), Error> {
        let sectors = self.read_sectors(RECORD_SECTORS)?;
        let (slot, generation) = match latest(&sectors).map_err(|_| Error::Invalid)? {
            Some((slot, record)) => (1 - slot, next_generation(record.generation)?),
            None => (0, 1),
        };
        let bytes = encode(generation, text).map_err(|_| Error::InvalidNote)?;
        Ok(self.disk.write(u64::from(RECORD_SECTORS[slot]), &bytes)?)
    }

    pub fn read_directory(&mut self) -> Result<SavedDirectory, Error> {
        self.open_directory().map(|(_, directory)| directory)
    }

    pub fn update_directory(
        &mut self,
        update: impl FnOnce(&mut SavedDirectory) -> Result<(), FileError>,
    ) -> Result<(), Error> {
        let (prior, mut directory) = self.open_directory()?;
        update(&mut directory).map_err(Error::File)?;
        self.commit_directory(prior, &directory)
    }

    fn open_directory(&mut self) -> Result<(Snapshot, SavedDirectory), Error> {
        let headers = self.read_sectors(CATALOG_SECTORS)?;
        let catalogs = headers.each_ref().map(Catalog::decode);
        let mut order = [0, 1];
        if catalogs[1].as_ref().map(|catalog| catalog.generation)
            >= catalogs[0].as_ref().map(|catalog| catalog.generation)
        {
            order.swap(0, 1);
        }
        for index in order {
            if let Some(catalog) = &catalogs[index]
                && let Some(directory) = self.read_payload(index, catalog)?
            {
                return Ok((Snapshot::Current(index, catalog.generation), directory));
            }
        }
        let opened =
            self.open_legacy_directory(headers.iter().all(|sector| *sector == [0; SECTOR_BYTES]))?;
        // A legacy directory is the predecessor of the first packed generation
        // only. Once a later packed generation committed, it is stale.
        let newest = catalogs
            .iter()
            .flatten()
            .map(|catalog| catalog.generation)
            .max();
        if let (Snapshot::Legacy(generation), Some(newest)) = (opened.0, newest)
            && newest > next_generation(generation)?
        {
            return Err(Error::Invalid);
        }
        Ok(opened)
    }

    fn open_legacy_directory(
        &mut self,
        blank_catalogs: bool,
    ) -> Result<(Snapshot, SavedDirectory), Error> {
        let legacy = self.read_sectors(LEGACY_DIRECTORY_SECTORS)?;
        let wide: [DirectorySnapshot; 2] = [
            self.read_sectors(DIRECTORY_SECTORS[0])?,
            self.read_sectors(DIRECTORY_SECTORS[1])?,
        ];
        match latest_directory(&legacy, &wide).map_err(|_| Error::Invalid)? {
            Some((_, generation, directory)) => {
                let mut saved = SavedDirectory::new();
                for file in directory.files() {
                    saved.write(file.name(), file.text()).map_err(Error::File)?;
                }
                Ok((Snapshot::Legacy(generation), saved))
            }
            None if blank_catalogs => Ok((Snapshot::Empty, SavedDirectory::new())),
            None => Err(Error::Invalid),
        }
    }

    fn read_payload(
        &mut self,
        slot: usize,
        catalog: &Catalog<'_>,
    ) -> Result<Option<SavedDirectory>, Error> {
        let mut payload = [[0; SECTOR_BYTES]; PAYLOAD_SECTORS];
        let sectors = catalog.payload_len.div_ceil(SECTOR_BYTES);
        for (index, bytes) in payload[..sectors].iter_mut().enumerate() {
            *bytes = self.disk.read(u64::from(payload_sector(slot, index)))?;
        }
        Ok(catalog.fill(&payload))
    }

    fn commit_directory(
        &mut self,
        prior: Snapshot,
        directory: &SavedDirectory,
    ) -> Result<(), Error> {
        let (slot, generation) = match prior {
            Snapshot::Current(index, generation) => (1 - index, next_generation(generation)?),
            Snapshot::Legacy(generation) => (0, next_generation(generation)?),
            Snapshot::Empty => (0, 1),
        };
        let mut payload: Payload = [[0; SECTOR_BYTES]; PAYLOAD_SECTORS];
        let (catalog, length) = super::catalog::encode(directory, generation, &mut payload);

        // Invalidate the alternate catalog before reusing any of its payload.
        self.disk
            .write(u64::from(CATALOG_SECTORS[slot]), &[0; SECTOR_BYTES])?;
        let sectors = length.div_ceil(SECTOR_BYTES);
        for (index, bytes) in payload[..sectors].iter().enumerate() {
            self.disk
                .write(u64::from(payload_sector(slot, index)), bytes)?;
        }
        Ok(self
            .disk
            .write(u64::from(CATALOG_SECTORS[slot]), &catalog)?)
    }

    fn read_sectors<const N: usize>(&mut self, sectors: [u32; N]) -> Result<[Sector; N], Error> {
        let mut data = [[0; SECTOR_BYTES]; N];
        for (sector, bytes) in sectors.into_iter().zip(&mut data) {
            *bytes = self.disk.read(u64::from(sector))?;
        }
        Ok(data)
    }
}

fn payload_sector(slot: usize, index: usize) -> u32 {
    CATALOG_SECTORS[slot] + 1 + index as u32
}

pub(super) fn next_generation(generation: u64) -> Result<u64, Error> {
    generation.checked_add(1).ok_or(Error::Invalid)
}
