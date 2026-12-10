//! Milestone 128: tenant filesystem namespaces (ADR 0128). The domain
//! supervisor binds tenants A and B, and A's subdomain A1, to directories
//! of a version-2 data volume, and each tenant's task checks what it
//! reaches. The host then checks every record's owner, adds records of the
//! system inside A's namespace, and a second boot over ATA binds the same
//! directories again: A's records are back, and the system's are
//! read-only to it. A version-1 volume records no owners and refuses every
//! binding.

use std::{collections::BTreeSet, path::Path, time::SystemTime};

use nova_abi::storage::data::Kind;

use super::{Guest, Scratch};
use crate::Result;
use crate::vfs_disk::{self, Format, V2_BYTES, Version};

const OWNER_A: u64 = 101;
const OWNER_B: u64 = 102;

pub fn test(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("namespaces-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(V2_BYTES))?;

    let mut command = crate::qemu(disk, 128)?;
    crate::storage::attach_vfs(&mut command, &backing)?;
    let first = run(command, disk, "namespaces", false)?;
    let mut expected = vec![
        ("/tenants", 0),
        ("/tenants/a", OWNER_A),
        ("/tenants/a/inner", OWNER_A),
        ("/tenants/a/inner/inner.txt", OWNER_A),
        ("/tenants/a/notes", OWNER_A),
        ("/tenants/a/notes/b.txt", OWNER_A),
        ("/tenants/b", OWNER_B),
        ("/tenants/b/notes", OWNER_B),
        ("/tenants/b/notes/beta.txt", OWNER_B),
    ];
    check_owners(&backing, &expected)?;

    // The system's records inside A's namespace.
    {
        let mut volume = vfs_disk::open_writable(&backing)?;
        let a = storage(volume.lookup(["tenants", "a"]))?.id;
        let policy = storage(volume.create(a, "policy", Kind::File))?;
        storage(volume.write_at(policy, 0, b"system"))?;
        storage(volume.create(a, "locked", Kind::Directory))?;
    }
    expected.extend([("/tenants/a/locked", 0), ("/tenants/a/policy", 0)]);

    let mut command = crate::qemu(disk, 128)?;
    crate::storage::attach_vfs_ata(&mut command, &backing)?;
    let second = run(command, disk, "namespaces-ata", true)?;
    if second != first {
        return Err(
            format!("the second boot bound other directories: {second:?} after {first:?}").into(),
        );
    }
    check_owners(&backing, &expected)?;

    // Version 1 records no owners.
    let legacy = disk.with_extension(format!("namespaces-v1-{nonce}.img"));
    let _legacy_scratch = Scratch::new(&legacy);
    vfs_disk::create(&legacy, Format::Raw)?;
    let mut command = crate::qemu(disk, 128)?;
    crate::storage::attach_vfs(&mut command, &legacy)?;
    let mut guest = Guest::start_configured(command, disk, "namespaces-v1", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"run namespaces\r", 1)?;
    if !trace.contains("Domains: FAILED: bind A")
        || !trace.contains("Namespaces finished with errors.")
        || trace.contains("Domain namespace:")
    {
        return Err(format!(
            "a version-1 volume took a namespace. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    println!(
        "Namespaces: tenants A, A1 and B at directories {}, {} and {}, with owners checked across two boots; refused on version 1.",
        first[0], first[1], first[2]
    );
    Ok(())
}

/// Run the scenario and return the directories of A, A1 and B.
fn run(command: std::process::Command, disk: &Path, case: &str, again: bool) -> Result<[u64; 3]> {
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"run namespaces\r", 1)?;
    let roots = verify(&trace, again)
        .map_err(|error| format!("{case}: {error}. See {}", guest.log.display()))?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(roots)
}

fn verify(trace: &str, again: bool) -> Result<[u64; 3]> {
    if !trace.contains("Namespaces completed.") || trace.contains("FAILED") {
        return Err("the scenario failed".into());
    }
    let summary = line(trace, "Namespaces: A at ")?;
    let numbers: Vec<u64> = summary
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    let [a, _, a1, b, refused] = numbers[..] else {
        return Err(format!("unexpected summary {summary:?}").into());
    };
    if refused != 10 {
        return Err(format!("{refused} bindings refused, expected 10").into());
    }
    for (root, owner) in [(a, OWNER_A), (a1, OWNER_A), (b, OWNER_B)] {
        let bound = format!("directory={root} owner={owner}");
        if !trace
            .lines()
            .any(|line| line.starts_with("Domain namespace: ") && line.ends_with(&bound))
        {
            return Err(format!("missing binding {bound:?}").into());
        }
    }
    let a_names: &[&str] = if again {
        &["inner", "locked", "notes", "policy"]
    } else {
        &["inner", "notes"]
    };
    for (tenant, names) in [
        ("A", a_names),
        ("B", &["notes"][..]),
        ("A1", &["inner.txt"][..]),
    ] {
        let text = line(trace, &format!("Namespace {tenant}: /data holds "))?;
        let (listing, rest) = text
            .split_once("; ")
            .ok_or_else(|| format!("unexpected line {text:?}"))?;
        let found: BTreeSet<_> = listing.split(' ').collect();
        let wanted: BTreeSet<_> = names.iter().copied().collect();
        if found != wanted {
            return Err(format!("tenant {tenant} sees {found:?}, expected {wanted:?}").into());
        }
        if !rest.starts_with("7 escapes refused") {
            return Err(format!("tenant {tenant}: {rest:?}").into());
        }
        if tenant == "A" && again != rest.contains("the system's records are read-only") {
            return Err("tenant A's checks of the system's records differ".into());
        }
    }
    line(trace, "Namespace C: every path refused.")?;
    line(trace, "Namespace A1: an open file stayed.")?;
    Ok([a, a1, b])
}

fn line<'a>(trace: &'a str, prefix: &str) -> Result<&'a str> {
    trace
        .lines()
        .find_map(|line| line.trim_end().strip_prefix(prefix))
        .ok_or_else(|| format!("missing line {prefix:?}").into())
}

/// Every record below `/tenants` must have its expected owner.
fn check_owners(backing: &Path, expected: &[(&str, u64)]) -> Result<()> {
    let mut volume = vfs_disk::open(backing)?;
    let found: Vec<(String, u64)> = vfs_disk::owners(&mut volume)?
        .into_iter()
        .filter(|(path, _)| path.starts_with("/tenants"))
        .collect();
    let mut wanted: Vec<(String, u64)> = expected
        .iter()
        .map(|&(path, owner)| (path.to_string(), owner))
        .collect();
    wanted.sort();
    if found != wanted {
        return Err(format!("volume owners {found:?}, expected {wanted:?}").into());
    }
    let nova_abi::storage::data_volume::DataVolume::V2(volume) = &mut volume else {
        return Err("expected a version-2 volume".into());
    };
    volume
        .check(|_, _| {})
        .map_err(|error| format!("invalid version-2 volume: {error:?}"))?;
    Ok(())
}

fn storage<T>(result: std::result::Result<T, impl std::fmt::Debug>) -> Result<T> {
    result.map_err(|error| format!("VFS disk: {error:?}").into())
}
