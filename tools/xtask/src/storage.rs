use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
};

use nova_abi::{
    ramfs::valid_name,
    storage::{
        DISK_BYTES, LEGACY_DISK_BYTES, SECTOR_BYTES, Sector,
        binary::{BinaryInfo, MAX_BINARY_BYTES},
        block::{BlockDevice, Error as BlockError},
        header,
        volume::{Error, Volume},
    },
};

use crate::{OUTPUT, Result, read_regular};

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
    if !metadata.is_file() || !matches!(metadata.len(), LEGACY_DISK_BYTES | DISK_BYTES) {
        return Err(format!("expected a NovaOS data disk at {}", path.display()).into());
    }
    let mut disk_header = [0; SECTOR_BYTES];
    File::open(path)?.read_exact(&mut disk_header)?;
    if disk_header != header() {
        return Err(format!("unrecognized NovaOS data disk at {}", path.display()).into());
    }
    Ok(())
}

pub fn lock_disk(path: &Path) -> Result<File> {
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".nova.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    file.try_lock()
        .map_err(|error| format!("data disk {} is in use: {error}", path.display()))?;
    Ok(file)
}

struct DiskFile(File);

impl BlockDevice for DiskFile {
    fn read(&mut self, sector: u32) -> std::result::Result<Sector, BlockError> {
        let mut bytes = [0; SECTOR_BYTES];
        self.0
            .seek(SeekFrom::Start(u64::from(sector) * SECTOR_BYTES as u64))
            .and_then(|_| self.0.read_exact(&mut bytes))
            .map_err(|_| BlockError::Device)?;
        Ok(bytes)
    }

    fn write(&mut self, sector: u32, data: &Sector) -> std::result::Result<(), BlockError> {
        self.0
            .seek(SeekFrom::Start(u64::from(sector) * SECTOR_BYTES as u64))
            .and_then(|_| self.0.write_all(data))
            .and_then(|()| self.0.sync_data())
            .map_err(|_| BlockError::Device)
    }
}

pub fn put_binary(path: &Path, name: &str, input: &Path) -> Result<()> {
    let bytes = read_regular(input, MAX_BINARY_BYTES)?;
    let info = store_binary(path, name, &bytes)?;
    println!(
        "Stored {name}: {} bytes, checksum {:08x}",
        info.bytes, info.checksum
    );
    Ok(())
}

pub fn store_binary(path: &Path, name: &str, bytes: &[u8]) -> Result<BinaryInfo> {
    if !valid_name(name) || !(1..=MAX_BINARY_BYTES).contains(&bytes.len()) {
        return Err("invalid binary name or size".into());
    }
    let path = prepare(path)?;
    let _disk_lock = lock_disk(&path)?;
    let file = OpenOptions::new().read(true).write(true).open(&path)?;
    file.try_lock()
        .map_err(|error| format!("cannot lock {}: {error}", path.display()))?;
    validate(&path)?;
    if file.metadata()?.len() == LEGACY_DISK_BYTES {
        file.set_len(DISK_BYTES)?;
        file.sync_all()?;
    }
    let mut volume = Volume::open(DiskFile(file))
        .map_err(|error| format!("invalid binary volume {}: {error:?}", path.display()))?;
    volume
        .store_binary(name, bytes)
        .map_err(|error| match error {
            Error::BinaryInUse => {
                format!("{name} is in use by an installed package or its previous version").into()
            }
            _ => format!("binary write on {}: {error:?}", path.display()).into(),
        })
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
