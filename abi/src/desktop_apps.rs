//! Installed package names used by the desktop launcher.

use crate::{
    package::{MAX_NAME, Version, valid_name},
    storage::vfs_packages::PACKAGE_LIMIT,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PackageName {
    bytes: [u8; MAX_NAME],
    len: u8,
}

impl PackageName {
    const EMPTY: Self = Self {
        bytes: [0; MAX_NAME],
        len: 0,
    };

    pub fn new(name: &str) -> Option<Self> {
        if !valid_name(name) {
            return None;
        }
        let mut entry = Self::EMPTY;
        entry.bytes[..name.len()].copy_from_slice(name.as_bytes());
        entry.len = name.len() as u8;
        Some(entry)
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("validated package name")
    }
}

pub struct InstalledApps {
    names: [PackageName; PACKAGE_LIMIT],
    len: usize,
}

impl Default for InstalledApps {
    fn default() -> Self {
        Self {
            names: [PackageName::EMPTY; PACKAGE_LIMIT],
            len: 0,
        }
    }
}

impl InstalledApps {
    /// Decode the package registry's complete `NAME VERSION` rows, excluding
    /// the terminating NUL. Keep the same package names as the launch gate.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let text = core::str::from_utf8(bytes).ok()?;
        if !text.is_empty() && !text.ends_with('\n') {
            return None;
        }
        let mut result = Self::default();
        for line in text.split_terminator('\n') {
            let (name, version) = line.split_once(' ')?;
            version.parse::<Version>().ok()?;
            *result.names.get_mut(result.len)? = PackageName::new(name)?;
            result.len += 1;
        }
        let names = &mut result.names[..result.len];
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            return None;
        }
        Some(result)
    }

    pub fn names(&self) -> &[PackageName] {
        &self.names[..self.len]
    }
}
