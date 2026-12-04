use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use nova_abi::{
    elf::MAX_FILE_SIZE,
    package::{Dependencies, Dependency, MAX_DEPENDENCIES, MAX_PACKAGE_SIZE, Package, Version},
};

use crate::{Result, read_regular};

pub fn encode(input: &Path, name: &str, version: Version) -> Result<Vec<u8>> {
    encode_with_dependencies(input, name, version, Dependencies::default())
}

pub fn encode_with_dependencies(
    input: &Path,
    name: &str,
    version: Version,
    dependencies: Dependencies,
) -> Result<Vec<u8>> {
    let executable = read_regular(input, MAX_FILE_SIZE)?;
    let package = Package::new(name, version, &executable)
        .and_then(|package| package.with_dependencies(dependencies))
        .map_err(|reason| format!("{}: {reason}", input.display()))?;
    let mut result = package.header().to_vec();
    result.extend_from_slice(name.as_bytes());
    for dependency in dependencies.iter() {
        result.extend_from_slice(&dependency.encode());
    }
    result.extend_from_slice(&executable);
    Ok(result)
}

pub fn build(
    input: &Path,
    output: &Path,
    name: &str,
    version: Version,
    options: &[String],
) -> Result<()> {
    if output.extension().and_then(|suffix| suffix.to_str()) != Some("npkg") {
        return Err("package output must use the .npkg extension".into());
    }
    let (pairs, remainder) = options.as_chunks::<2>();
    if !remainder.is_empty() || pairs.len() > MAX_DEPENDENCIES {
        return Err("expected up to two --requires NAME=MAJOR.MINOR.PATCH options".into());
    }
    let requirements = pairs
        .iter()
        .map(|[flag, value]| {
            if flag != "--requires" {
                return Err("expected --requires NAME=MAJOR.MINOR.PATCH");
            }
            let (name, minimum) = value
                .split_once('=')
                .ok_or("expected --requires NAME=MAJOR.MINOR.PATCH")?;
            Dependency::new(name, minimum.parse()?)
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let package =
        encode_with_dependencies(input, name, version, Dependencies::new(name, requirements)?)?;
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
    for dependency in package.dependencies().iter() {
        println!("Requires {} >= {}", dependency.name(), dependency.minimum);
    }
    Ok(())
}

pub fn parse<'a>(path: &Path, bytes: &'a [u8]) -> Result<Package<'a>> {
    Package::parse(bytes).map_err(|reason| format!("{}: {reason}", path.display()).into())
}
