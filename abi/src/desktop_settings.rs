//! The desktop's one versioned preference on the writable VFS volume.

use crate::storage::{
    block::BlockDevice,
    data::{Error, Kind},
    data_volume::DataVolume,
    vfs_packages::SYSTEM,
};

pub const THEME_FILE: &str = "desktop-theme";
const VERSION: &[u8; 7] = b"NOVATH\x01";
const RECORD_BYTES: usize = VERSION.len() + 1;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u64)]
pub enum Theme {
    #[default]
    Default = 0,
    Contrast = 1,
}

impl Theme {
    pub const ALL: [Self; 2] = [Self::Default, Self::Contrast];

    pub const fn from_code(code: u64) -> Option<Self> {
        match code {
            0 => Some(Self::Default),
            1 => Some(Self::Contrast),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Contrast => "Contrast",
        }
    }
}

pub fn load<D: BlockDevice>(volume: &mut DataVolume<'_, D>) -> Result<Theme, Error> {
    let node = volume.lookup([SYSTEM, THEME_FILE])?;
    // First-time creation can leave an empty entry if power is interrupted.
    if node.kind == Kind::File && node.len == 0 {
        return Err(Error::NotFound);
    }
    if node.kind != Kind::File || node.len != RECORD_BYTES {
        return Err(Error::Invalid);
    }
    let mut bytes = [0; RECORD_BYTES];
    if volume.read_at(node.id, 0, &mut bytes)? != RECORD_BYTES || !bytes.starts_with(VERSION) {
        return Err(Error::Invalid);
    }
    Theme::from_code(u64::from(bytes[VERSION.len()])).ok_or(Error::Invalid)
}

pub fn save<D: BlockDevice>(volume: &mut DataVolume<'_, D>, theme: Theme) -> Result<(), Error> {
    let id = match volume.lookup([SYSTEM, THEME_FILE]) {
        Ok(node) if node.kind == Kind::File && node.len == 0 => node.id,
        Ok(node) if node.kind == Kind::File && node.len == RECORD_BYTES => {
            let mut prefix = [0; VERSION.len()];
            if volume.read_at(node.id, 0, &mut prefix)? != prefix.len() || &prefix != VERSION {
                return Err(Error::Invalid);
            }
            node.id
        }
        Err(Error::NotFound) => {
            let system = volume.lookup([SYSTEM])?;
            volume.create(system.id, THEME_FILE, Kind::File)?
        }
        Ok(_) => return Err(Error::Invalid),
        Err(error) => return Err(error),
    };
    let mut bytes = [0; RECORD_BYTES];
    bytes[..VERSION.len()].copy_from_slice(VERSION);
    bytes[VERSION.len()] = theme as u8;
    volume.write_at(id, 0, &bytes)?;
    Ok(())
}
