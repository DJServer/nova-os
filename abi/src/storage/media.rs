use super::{
    SECTOR_BYTES,
    block::{BlockDevice, Error as BlockError, Extent},
    data, gpt,
};

pub const VOLUME_SECTORS: u64 = data::IMAGE_BYTES / SECTOR_BYTES as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Block(BlockError),
    Gpt(gpt::Error),
    Unformatted,
    TooSmall,
}

impl From<BlockError> for Error {
    fn from(error: BlockError) -> Self {
        Self::Block(error)
    }
}

impl From<gpt::Error> for Error {
    fn from(error: gpt::Error) -> Self {
        match error {
            gpt::Error::Block(error) => Self::Block(error),
            _ => Self::Gpt(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub extent: Extent,
    pub tables: Option<gpt::Tables>,
}

/// Recognize the existing raw volume or one typed GPT partition, then expose
/// only the fixed-size region used by the current NOVA-V01 filesystem.
pub fn discover(disk: &mut impl BlockDevice, capacity: u64) -> Result<Layout, Error> {
    let first = disk.read(0)?;
    let (start, tables) = if data::is_header(&first) {
        (0, None)
    } else if gpt::has_protective_entry(&first) {
        let selected = gpt::discover(disk, capacity, &first)?;
        if selected.partition.sectors() < VOLUME_SECTORS {
            return Err(Error::TooSmall);
        }
        let start = selected.partition.first();
        if !data::is_header(&disk.read(start)?) {
            return Err(Error::Unformatted);
        }
        (u64::from(start), Some(selected.tables))
    } else {
        return Err(Error::Unformatted);
    };
    let extent = Extent::new(start, start + VOLUME_SECTORS - 1, capacity).ok_or(Error::TooSmall)?;
    Ok(Layout { extent, tables })
}
