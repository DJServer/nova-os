use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use nova_abi::{
    elf::MAX_FILE_SIZE,
    ramfs::{Archive, MAGIC, MAX_FILES, valid_name},
};

use crate::{OUTPUT, Result, artifact, freestanding};

pub fn image(user_feature: Option<&str>, applications: &[PathBuf], probe: bool) -> Result<PathBuf> {
    let count = 2 + if probe { 2 } else { applications.len() };
    if count > MAX_FILES {
        return Err(format!("expected at most {} additional ELFs", MAX_FILES - 2).into());
    }
    let mut bytes = MAGIC.to_vec();
    bytes.push(count as u8);
    for (name, binary) in [("shell.elf", "nova-shell"), ("hello.elf", "nova-app")] {
        append_file(&mut bytes, name, &artifact(binary, user_feature))?;
    }
    if probe {
        let feature = Some("shell-app-fault-probe");
        freestanding("build", "nova-user", feature)?;
        append_file(&mut bytes, "fault.elf", &artifact("nova-app", feature))?;
        append(&mut bytes, "broken.elf", b"invalid ELF")?;
    } else {
        for path in applications {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| name.ends_with(".elf") && valid_name(name))
                .ok_or_else(|| {
                    format!("invalid RAM filesystem ELF filename: {}", path.display())
                })?;
            append_file(&mut bytes, name, path)?;
        }
    }
    Archive::parse(&bytes)?;
    let path = Path::new(OUTPUT).join("ramfs.bin");
    fs::write(&path, bytes)?;
    Ok(path)
}

fn append_file(bytes: &mut Vec<u8>, name: &str, path: &Path) -> Result<()> {
    if !fs::metadata(path)?.is_file() {
        return Err(format!("expected a regular ELF file: {}", path.display()).into());
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take((MAX_FILE_SIZE + 1) as u64)
        .read_to_end(&mut data)?;
    append(bytes, name, &data)
}

fn append(bytes: &mut Vec<u8>, name: &str, data: &[u8]) -> Result<()> {
    if !valid_name(name) || !(1..=MAX_FILE_SIZE).contains(&data.len()) {
        return Err(format!("invalid RAM filesystem name or file size: {name}").into());
    }
    bytes.push(name.len() as u8);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(data);
    Ok(())
}
