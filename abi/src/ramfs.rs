use crate::elf::MAX_FILE_SIZE;

const LEGACY_MAGIC: &[u8; 8] = b"NOVA-RF1";
pub const MAGIC: &[u8; 8] = b"NOVA-RF2";
pub const MAX_FILES: usize = 4;
pub const MAX_NAME: usize = 24;
pub const MAX_IMAGE_SIZE: usize = MAGIC.len() + 1 + MAX_FILES * (5 + MAX_NAME + MAX_FILE_SIZE);

#[derive(Clone, Copy, Debug)]
pub struct File<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
}

pub struct Archive<'a> {
    files: [Option<File<'a>>; MAX_FILES],
}

impl<'a> Archive<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let (directory, extent_size) = if let Some(directory) = bytes.strip_prefix(MAGIC) {
            (directory, 4)
        } else if let Some(directory) = bytes.strip_prefix(LEGACY_MAGIC) {
            (directory, 2)
        } else {
            return Err("invalid RAM filesystem signature");
        };
        let (&count, mut rest) = directory
            .split_first()
            .ok_or("missing RAM filesystem file count")?;
        let count = usize::from(count);
        if count == 0 || count > MAX_FILES || bytes.len() > MAX_IMAGE_SIZE {
            return Err("invalid RAM filesystem size or file count");
        }
        let mut files: [Option<File<'_>>; MAX_FILES] = [None; MAX_FILES];
        for index in 0..count {
            let (&name_size, tail) = rest.split_first().ok_or("missing file header")?;
            let (size, tail) = tail
                .split_at_checked(extent_size)
                .ok_or("missing file extent")?;
            let mut extent = [0; 4];
            extent[..extent_size].copy_from_slice(size);
            let size = u32::from_le_bytes(extent) as usize;
            if !(1..=MAX_FILE_SIZE).contains(&size) {
                return Err("invalid file size");
            }
            let (name, tail) = tail
                .split_at_checked(usize::from(name_size))
                .ok_or("truncated file name")?;
            let name = core::str::from_utf8(name).map_err(|_| "invalid file name")?;
            if !valid_name(name)
                || files[..index]
                    .iter()
                    .flatten()
                    .any(|file| file.name == name)
            {
                return Err("invalid or duplicate file name");
            }
            let (data, tail) = tail.split_at_checked(size).ok_or("truncated file")?;
            files[index] = Some(File { name, bytes: data });
            rest = tail;
        }
        if !rest.is_empty() {
            return Err("trailing RAM filesystem data");
        }
        Ok(Self { files })
    }

    pub fn file(&self, index: usize) -> Option<File<'a>> {
        self.files.get(index).copied().flatten()
    }

    pub fn files(&self) -> impl Iterator<Item = File<'a>> + '_ {
        self.files.iter().copied().flatten()
    }
}

pub fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}
