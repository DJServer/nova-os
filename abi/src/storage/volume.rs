use super::{
    MAX_TEXT, RECORD_SECTORS, SECTOR_BYTES, Sector,
    block::{BlockDevice, Error as BlockError},
    encode,
    files::{
        DIRECTORY_SECTORS, Directory, DirectorySlot, DirectorySnapshot, FileError,
        LEGACY_DIRECTORY_SECTORS, latest_directory,
    },
    header, latest,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Block(BlockError),
    Invalid,
    Empty,
    InvalidNote,
    File(FileError),
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

pub struct Volume<D> {
    disk: D,
}

type Snapshot = Option<(DirectorySlot, u64)>;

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
        Ok(self.disk.write(RECORD_SECTORS[slot], &bytes)?)
    }

    pub fn read_directory(&mut self) -> Result<Directory, Error> {
        self.open_directory().map(|(_, directory)| directory)
    }

    pub fn update_directory(
        &mut self,
        update: impl FnOnce(&mut Directory) -> Result<(), FileError>,
    ) -> Result<(), Error> {
        let (prior, mut directory) = self.open_directory()?;
        update(&mut directory).map_err(Error::File)?;
        self.commit_directory(prior, &directory)
    }

    fn open_directory(&mut self) -> Result<(Snapshot, Directory), Error> {
        let legacy = self.read_sectors(LEGACY_DIRECTORY_SECTORS)?;
        let wide: [DirectorySnapshot; 2] = [
            self.read_sectors(DIRECTORY_SECTORS[0])?,
            self.read_sectors(DIRECTORY_SECTORS[1])?,
        ];
        match latest_directory(&legacy, &wide).map_err(|_| Error::Invalid)? {
            Some((slot, generation, directory)) => Ok((Some((slot, generation)), directory)),
            None => Ok((None, Directory::new())),
        }
    }

    fn commit_directory(&mut self, prior: Snapshot, directory: &Directory) -> Result<(), Error> {
        let (slot, generation) = match prior {
            Some((slot, generation)) => {
                let slot = match slot {
                    DirectorySlot::Wide(index) => 1 - index,
                    DirectorySlot::Legacy(_) => 0,
                };
                (slot, next_generation(generation)?)
            }
            None => (0, 1),
        };
        let sectors = DIRECTORY_SECTORS[slot];
        let data = directory.encode(generation).map_err(|_| Error::Invalid)?;

        // Keep the current slot readable until the alternate header is durable.
        self.disk.write(sectors[0], &[0; SECTOR_BYTES])?;
        for (&sector, bytes) in sectors[1..].iter().zip(&data[1..]) {
            self.disk.write(sector, bytes)?;
        }
        Ok(self.disk.write(sectors[0], &data[0])?)
    }

    fn read_sectors<const N: usize>(&mut self, sectors: [u32; N]) -> Result<[Sector; N], Error> {
        let mut data = [[0; SECTOR_BYTES]; N];
        for (sector, bytes) in sectors.into_iter().zip(&mut data) {
            *bytes = self.disk.read(sector)?;
        }
        Ok(data)
    }
}

fn next_generation(generation: u64) -> Result<u64, Error> {
    generation.checked_add(1).ok_or(Error::Invalid)
}
