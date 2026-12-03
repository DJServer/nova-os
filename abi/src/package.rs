use core::{fmt, str::FromStr};

use crate::{
    elf::{MAX_FILE_SIZE, UserElf},
    ramfs::MAX_NAME as MAX_BOOT_NAME,
};

const MAGIC: [u8; 8] = *b"NOVA-PK1";
const ABI_VERSION: u16 = 1;
const HEADER_SIZE: usize = 22;
pub const MAX_NAME: usize = MAX_BOOT_NAME - ".elf".len();
pub const MAX_PACKAGE_SIZE: usize = HEADER_SIZE + MAX_NAME + MAX_FILE_SIZE;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version(pub u16, pub u16, pub u16);

impl FromStr for Version {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "expected a version in MAJOR.MINOR.PATCH format";
        let mut parts = text.split('.');
        let mut component = || {
            let part = parts.next().ok_or(INVALID)?;
            if !part.bytes().all(|byte| byte.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return Err(INVALID);
            }
            part.parse::<u16>().map_err(|_| INVALID)
        };
        let version = Self(component()?, component()?, component()?);
        if parts.next().is_some() {
            return Err(INVALID);
        }
        Ok(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(output, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub fn valid_name(name: &str) -> bool {
    let identifier = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let bytes = name.as_bytes();
    bytes.len() <= MAX_NAME
        && bytes.first().copied().is_some_and(identifier)
        && bytes.last().copied().is_some_and(identifier)
        && bytes
            .iter()
            .copied()
            .all(|byte| identifier(byte) || byte == b'-')
}

#[derive(Debug)]
pub struct Package<'a> {
    name: &'a str,
    version: Version,
    executable: &'a [u8],
}

impl<'a> Package<'a> {
    pub fn new(
        name: &'a str,
        version: Version,
        executable: &'a [u8],
    ) -> Result<Self, &'static str> {
        if !valid_name(name) {
            return Err("invalid package name");
        }
        let elf = UserElf::parse(executable)?;
        if elf.heap_base().is_none() {
            return Err("no room for a user heap");
        }
        Ok(Self {
            name,
            version,
            executable,
        })
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let (header, payload) = bytes
            .split_first_chunk::<HEADER_SIZE>()
            .ok_or("truncated package header")?;
        if header[..8] != MAGIC || header[11] != 0 || u16_at(header, 8) != ABI_VERSION {
            return Err("unsupported package format or ABI");
        }
        let (name, executable) = payload
            .split_at_checked(usize::from(header[10]))
            .ok_or("truncated package name")?;
        let name = core::str::from_utf8(name).map_err(|_| "invalid package name")?;
        let length = u32::from_le_bytes(header[18..22].try_into().expect("fixed header"));
        if usize::try_from(length).ok() != Some(executable.len()) {
            return Err("package executable length does not match the file");
        }
        Self::new(
            name,
            Version(u16_at(header, 12), u16_at(header, 14), u16_at(header, 16)),
            executable,
        )
    }

    pub fn name(&self) -> &'a str {
        self.name
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn executable(&self) -> &'a [u8] {
        self.executable
    }

    pub fn header(&self) -> [u8; HEADER_SIZE] {
        let mut header = [0; HEADER_SIZE];
        header[..8].copy_from_slice(&MAGIC);
        header[8..10].copy_from_slice(&ABI_VERSION.to_le_bytes());
        header[10] = self.name.len() as u8;
        header[12..14].copy_from_slice(&self.version.0.to_le_bytes());
        header[14..16].copy_from_slice(&self.version.1.to_le_bytes());
        header[16..18].copy_from_slice(&self.version.2.to_le_bytes());
        header[18..22].copy_from_slice(&(self.executable.len() as u32).to_le_bytes());
        header
    }
}

fn u16_at(header: &[u8; HEADER_SIZE], offset: usize) -> u16 {
    u16::from_le_bytes([header[offset], header[offset + 1]])
}
