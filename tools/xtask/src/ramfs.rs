use std::{
    fs,
    path::{Path, PathBuf},
};

use nova_abi::{
    elf::MAX_FILE_SIZE,
    package::MAX_PACKAGE_SIZE,
    ramfs::{Archive, MAGIC, MAX_FILES, valid_name},
};

use crate::{OUTPUT, Result, artifact, freestanding, package, read_regular};

pub fn image(
    user_feature: Option<&str>,
    applications: &[PathBuf],
    probe: bool,
    server: bool,
    domains: bool,
) -> Result<PathBuf> {
    // Console images without other applications also carry the desktop and
    // its notes application. The domains image carries the domain supervisor
    // and the resource manager instead.
    let desktop = !probe && !server && !domains && applications.is_empty();
    // A probe image carries two faulty programs; the desktop image the
    // server, its notes and the session's init; the domains image the
    // supervisor and the resource manager.
    let count = 2 + if desktop {
        3
    } else if server {
        1
    } else if probe || domains {
        2
    } else {
        applications.len()
    };
    if count > MAX_FILES {
        return Err(format!("expected at most {} additional applications", MAX_FILES - 2).into());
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
    } else if server {
        append_file(
            &mut bytes,
            "manager.elf",
            &artifact("nova-manager", user_feature),
        )?;
    } else if domains {
        append_file(
            &mut bytes,
            "domains.elf",
            &artifact("nova-domains", user_feature),
        )?;
        // The resource manager (ADR 0131).
        append_file(
            &mut bytes,
            "manager.elf",
            &artifact("nova-manager", user_feature),
        )?;
    } else if desktop {
        append_file(
            &mut bytes,
            "desktop.elf",
            &artifact("nova-desktop", user_feature),
        )?;
        append_file(
            &mut bytes,
            "notes.elf",
            &artifact("nova-notes", user_feature),
        )?;
        // Last, so the catalog keeps its other indices
        // (docs/adr/kernel-desktop-session-init.md).
        append_file(
            &mut bytes,
            "session.elf",
            &artifact("nova-session", user_feature),
        )?;
    } else {
        for path in applications {
            if path.extension().and_then(|suffix| suffix.to_str()) == Some("npkg") {
                let data = read_regular(path, MAX_PACKAGE_SIZE)?;
                let package = package::parse(path, &data)?;
                if package.dependencies().iter().next().is_some() {
                    return Err(format!(
                        "{} has dependencies and must be staged on a data disk",
                        path.display()
                    )
                    .into());
                }
                append(
                    &mut bytes,
                    &format!("{}.elf", package.name()),
                    package.executable(),
                )?;
                continue;
            }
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
    append(bytes, name, &read_regular(path, MAX_FILE_SIZE)?)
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
