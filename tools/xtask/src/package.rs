use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use nova_abi::{
    elf::MAX_FILE_SIZE,
    package::{MAX_PACKAGE_SIZE, Package, Version},
};

use crate::{Result, read_regular};

pub fn encode(input: &Path, name: &str, version: Version) -> Result<Vec<u8>> {
    let executable = read_regular(input, MAX_FILE_SIZE)?;
    let package = Package::new(name, version, &executable)
        .map_err(|reason| format!("{}: {reason}", input.display()))?;
    let mut result = package.header().to_vec();
    result.extend_from_slice(name.as_bytes());
    result.extend_from_slice(&executable);
    Ok(result)
}

pub fn build(input: &Path, output: &Path, name: &str, version: Version) -> Result<()> {
    if output.extension().and_then(|suffix| suffix.to_str()) != Some("npkg") {
        return Err("package output must use the .npkg extension".into());
    }
    let package = encode(input, name, version)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    if let Err(error) = file.write_all(&package).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(output);
        return Err(error.into());
    }
    println!("Packaged {name} {version} at {}", output.display());
    Ok(())
}

pub fn inspect(path: &Path) -> Result<()> {
    let bytes = read_regular(path, MAX_PACKAGE_SIZE)?;
    let package = parse(path, &bytes)?;
    println!("{} {}", package.name(), package.version());
    println!("NovaOS x86_64 ELF, {} bytes", package.executable().len());
    Ok(())
}

pub fn parse<'a>(path: &Path, bytes: &'a [u8]) -> Result<Package<'a>> {
    Package::parse(bytes).map_err(|reason| format!("{}: {reason}", path.display()).into())
}
