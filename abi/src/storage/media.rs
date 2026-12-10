use super::{
    SECTOR_BYTES,
    block::{BlockDevice, Error as BlockError, Extent},
    data,
    data_volume::{Format, format_of},
    gpt,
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
    pub format: Format,
}

/// Recognize a raw volume or one typed GPT partition. A version-1 volume
/// is the fixed 16 MiB region of its format; a version-2 volume fills the
/// disk or the partition.
pub fn discover(disk: &mut impl BlockDevice, capacity: u64) -> Result<Layout, Error> {
    let first = disk.read(0)?;
    let (start, end, tables, format) = if let Some(format) = format_of(&first) {
        (0, capacity, None, format)
    } else if gpt::has_protective_entry(&first) {
        let selected = gpt::discover(disk, capacity, &first)?;
        let start = selected.partition.first();
        let Some(format) = format_of(&disk.read(start)?) else {
            return Err(Error::Unformatted);
        };
        (
            start,
            selected.partition.last() + 1,
            Some(selected.tables),
            format,
        )
    } else {
        return Err(Error::Unformatted);
    };
    let end = match format {
        Format::V1 if end - start < VOLUME_SECTORS => return Err(Error::TooSmall),
        Format::V1 => start + VOLUME_SECTORS,
        Format::V2 => end,
    };
    let extent = Extent::new(start, end - 1, capacity).ok_or(Error::TooSmall)?;
    Ok(Layout {
        extent,
        tables,
        format,
    })
}
