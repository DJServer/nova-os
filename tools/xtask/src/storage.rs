use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

use nova_abi::storage::{DISK_BYTES, SECTOR_BYTES, header};

use crate::{OUTPUT, Result};

pub fn prepare(path: &Path) -> Result<PathBuf> {
    let path = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let name = path.file_name().ok_or("expected a data disk filename")?;
            let directory = path.parent().ok_or("expected a data disk directory")?;
            directory.canonicalize()?.join(name)
        }
        Err(error) => return Err(error.into()),
    };
    let output = fs::canonicalize(OUTPUT)?;
    for name in [
        "serial-console.img",
        "staging.img",
        "ramfs.bin",
        "vars.fd",
        "xtask.lock",
    ] {
        let candidate = output.join(name);
        if candidate == path
            || candidate
                .canonicalize()
                .is_ok_and(|candidate| candidate == path)
        {
            return Err("the data disk path conflicts with a generated console file".into());
        }
    }
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.set_len(DISK_BYTES)?;
            file.write_all(&header())?;
            file.sync_all()?;
            println!("Created data disk {}", path.display());
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => validate(&path)?,
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

fn validate(path: &Path) -> Result<()> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() != DISK_BYTES {
        return Err(format!("expected a NovaOS data disk at {}", path.display()).into());
    }
    let mut disk_header = [0; SECTOR_BYTES];
    File::open(path)?.read_exact(&mut disk_header)?;
    if disk_header != header() {
        return Err(format!("unrecognized NovaOS data disk at {}", path.display()).into());
    }
    Ok(())
}

pub fn attach(command: &mut Command, path: &Path) -> Result<()> {
    let path = path
        .to_str()
        .ok_or("data disk path must be UTF-8")?
        .replace(',', ",,");
    command
        .args([
            "-device",
            "isa-ide,id=nova-store,iobase=0x170,iobase2=0x376,irq=15",
        ])
        .arg("-drive")
        .arg(format!(
            "if=none,id=nova-data,format=raw,snapshot=off,file={path}"
        ))
        .args([
            "-device",
            "ide-hd,bus=nova-store.0,drive=nova-data,rerror=report,werror=report",
        ]);
    Ok(())
}
