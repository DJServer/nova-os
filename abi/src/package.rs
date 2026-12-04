use core::{fmt, str::FromStr};

use crate::{
    elf::{MAX_FILE_SIZE, UserElf},
    ramfs::MAX_NAME as MAX_BOOT_NAME,
};

const MAGIC: [u8; 8] = *b"NOVA-PK1";
const DEPENDENCY_MAGIC: [u8; 8] = *b"NOVA-PK2";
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

impl Version {
    pub const fn to_word(self) -> u64 {
        (self.0 as u64) << 32 | (self.1 as u64) << 16 | self.2 as u64
    }

    pub const fn from_word(word: u64) -> Self {
        Self((word >> 32) as u16, (word >> 16) as u16, word as u16)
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

pub const MAX_DEPENDENCIES: usize = 2;
pub const DEPENDENCY_BYTES: usize = 1 + 6 + MAX_NAME;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dependency {
    name: [u8; MAX_NAME],
    len: u8,
    pub minimum: Version,
}

impl Dependency {
    pub fn new(name: &str, minimum: Version) -> Result<Self, &'static str> {
        if !valid_name(name) {
            return Err("invalid dependency name");
        }
        let mut bytes = [0; MAX_NAME];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self {
            name: bytes,
            len: name.len() as u8,
            minimum,
        })
    }

    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..usize::from(self.len)]).expect("validated dependency")
    }

    pub fn encode(self) -> [u8; DEPENDENCY_BYTES] {
        let mut bytes = [0; DEPENDENCY_BYTES];
        bytes[0] = self.len;
        bytes[1..3].copy_from_slice(&self.minimum.0.to_le_bytes());
        bytes[3..5].copy_from_slice(&self.minimum.1.to_le_bytes());
        bytes[5..7].copy_from_slice(&self.minimum.2.to_le_bytes());
        bytes[7..].copy_from_slice(&self.name);
        bytes
    }

    fn decode(bytes: &[u8; DEPENDENCY_BYTES]) -> Result<Self, &'static str> {
        let name = bytes[7..]
            .get(..usize::from(bytes[0]))
            .ok_or("invalid dependency name length")?;
        let name = core::str::from_utf8(name).map_err(|_| "invalid dependency name")?;
        Self::new(
            name,
            Version(u16_at(bytes, 1), u16_at(bytes, 3), u16_at(bytes, 5)),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Dependencies([Option<Dependency>; MAX_DEPENDENCIES]);

impl Dependencies {
    pub fn new(
        owner: &str,
        dependencies: impl IntoIterator<Item = Dependency>,
    ) -> Result<Self, &'static str> {
        let mut result = Self::default();
        for (index, dependency) in dependencies.into_iter().enumerate() {
            if index == MAX_DEPENDENCIES
                || dependency.name() == owner
                || result.iter().any(|prior| prior.name() == dependency.name())
            {
                return Err("too many, duplicate or self-referencing dependencies");
            }
            result.0[index] = Some(dependency);
        }
        Ok(result)
    }

    pub fn decode(owner: &str, count: usize, bytes: &[u8]) -> Result<Self, &'static str> {
        let (records, _) = bytes.as_chunks::<DEPENDENCY_BYTES>();
        let records = records
            .get(..count)
            .filter(|records| records.len() <= MAX_DEPENDENCIES)
            .ok_or("invalid dependency count")?;
        let mut dependencies = [None; MAX_DEPENDENCIES];
        for (slot, record) in dependencies.iter_mut().zip(records) {
            *slot = Some(Dependency::decode(record)?);
        }
        Self::new(owner, dependencies.into_iter().flatten())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Dependency> {
        self.0.iter().flatten()
    }
}

#[derive(Debug)]
pub struct Package<'a> {
    name: &'a str,
    version: Version,
    executable: &'a [u8],
    dependencies: Dependencies,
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
            dependencies: Dependencies::default(),
        })
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let (header, payload) = bytes
            .split_first_chunk::<HEADER_SIZE>()
            .ok_or("truncated package header")?;
        let count = match &header[..8] {
            magic if magic == MAGIC && header[11] == 0 => 0,
            magic
                if magic == DEPENDENCY_MAGIC
                    && (1..=MAX_DEPENDENCIES).contains(&usize::from(header[11])) =>
            {
                usize::from(header[11])
            }
            _ => return Err("unsupported package format or ABI"),
        };
        if u16_at(header, 8) != ABI_VERSION || bytes.len() > MAX_PACKAGE_SIZE {
            return Err("unsupported package format or ABI");
        }
        let (name, payload) = payload
            .split_at_checked(usize::from(header[10]))
            .ok_or("truncated package name")?;
        let name = core::str::from_utf8(name).map_err(|_| "invalid package name")?;
        let (dependencies, executable) = payload
            .split_at_checked(count * DEPENDENCY_BYTES)
            .ok_or("truncated dependencies")?;
        let dependencies = Dependencies::decode(name, count, dependencies)?;
        let length = u32::from_le_bytes(header[18..22].try_into().expect("fixed header"));
        if usize::try_from(length).ok() != Some(executable.len()) {
            return Err("package executable length does not match the file");
        }
        Self::new(
            name,
            Version(u16_at(header, 12), u16_at(header, 14), u16_at(header, 16)),
            executable,
        )?
        .with_dependencies(dependencies)
    }

    pub fn with_dependencies(mut self, dependencies: Dependencies) -> Result<Self, &'static str> {
        let dependencies = Dependencies::new(self.name, dependencies.iter().copied())?;
        if HEADER_SIZE
            + self.name.len()
            + dependencies.iter().count() * DEPENDENCY_BYTES
            + self.executable.len()
            > MAX_PACKAGE_SIZE
        {
            return Err("package exceeds the binary slot size");
        }
        self.dependencies = dependencies;
        Ok(self)
    }

    pub fn dependencies(&self) -> Dependencies {
        self.dependencies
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
        let count = self.dependencies.iter().count();
        header[..8].copy_from_slice(if count == 0 {
            &MAGIC
        } else {
            &DEPENDENCY_MAGIC
        });
        header[11] = count as u8;
        header[8..10].copy_from_slice(&ABI_VERSION.to_le_bytes());
        header[10] = self.name.len() as u8;
        header[12..14].copy_from_slice(&self.version.0.to_le_bytes());
        header[14..16].copy_from_slice(&self.version.1.to_le_bytes());
        header[16..18].copy_from_slice(&self.version.2.to_le_bytes());
        header[18..22].copy_from_slice(&(self.executable.len() as u32).to_le_bytes());
        header
    }
}

fn u16_at(header: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([header[offset], header[offset + 1]])
}
