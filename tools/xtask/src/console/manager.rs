//! Milestone 131: the resource manager and the tenant lifecycle (ADR 0131).
//! The host installs the workload package on a version-2 volume. In three
//! boots of the domains image on that volume, the manager creates two
//! tenants from console commands, refuses invalid ones, changes a setting,
//! restores both from its configuration after a reboot, destroys one, and
//! after another reboot starts only the other. Each workload counts its
//! starts in its namespace, so the count shows that its records survived.
//! The host checks the configuration, the owners and the quota records.

use std::{
    path::Path,
    time::{Duration, Instant, SystemTime},
};

use super::{Guest, Scratch};
use crate::Result;
use crate::vfs_disk::{self, Format, Version};

const VOLUME_BYTES: u64 = 8 << 20;
const MANAGER: &str = "manager> ";
const PACKAGE: &str = "workload";
const SOURCE: &str = "workload.npkg";
const WEB: u64 = 1000;
const DB: u64 = 1001;
const CACHE: u64 = 1002;

pub fn test(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("manager-{nonce}.img"));
    let package = disk.with_extension(format!("manager-{nonce}.npkg"));
    let _scratch = Scratch::new(&backing);
    let _package_scratch = Scratch::new(&package);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(VOLUME_BYTES))?;
    crate::package::build(
        &crate::artifact("nova-workload", None),
        &package,
        PACKAGE,
        "1.0.0".parse()?,
        &[],
    )?;
    vfs_disk::install_package(&backing, SOURCE, &std::fs::read(&package)?)?;

    let first = first_boot(disk, &backing)?;
    let config = configuration(&backing)?;
    for expected in [
        "nova-tenants 1",
        "owners 1002",
        "capacity 400 40000",
        "tenant web package=workload owner=1000 frames=48:256 cpu=10000:20000 blocks=16:64 io=4:0 records=8",
        "tenant db package=workload owner=1001 frames=32:128 cpu=5000:20000 blocks=8:32",
    ] {
        if !config.lines().any(|line| line == expected) {
            return Err(format!("configuration lacks {expected:?}:\n{config}").into());
        }
    }
    if config.contains("big") || config.lines().count() != 5 {
        return Err(format!("unexpected configuration:\n{config}").into());
    }
    {
        // A refused tenant leaves no directory, and so no record of the
        // owner it was offered.
        let mut volume = vfs_disk::open(&backing)?;
        let owners = vfs_disk::owners(&mut volume)?;
        if owners.iter().any(|(path, owner)| {
            *owner == CACHE
                || path.starts_with("/tenants/spare")
                || path.starts_with("/tenants/big")
        }) {
            return Err(format!("a refused tenant left records: {owners:?}").into());
        }
    }
    second_boot(disk, &backing)?;
    let config = configuration(&backing)?;
    if config.contains("tenant db") || !config.contains("tenant web") {
        return Err(format!("db was not removed from the configuration:\n{config}").into());
    }
    {
        let mut volume = vfs_disk::open(&backing)?;
        let owners = vfs_disk::owners(&mut volume)?;
        if owners
            .iter()
            .any(|(path, owner)| *owner == DB || path.starts_with("/tenants/db"))
        {
            return Err(format!("db's records remain: {owners:?}").into());
        }
    }
    // A save that stopped after removing the old configuration leaves only
    // its replacement, which the manager takes at its next start.
    {
        let mut volume = vfs_disk::open_writable(&backing)?;
        let directory = volume
            .lookup(["manager"])
            .map_err(|error| format!("the manager's directory: {error:?}"))?;
        let file = volume
            .lookup(["manager", "tenants.conf"])
            .map_err(|error| format!("the configuration: {error:?}"))?;
        volume
            .rename(file.id, directory.id, "tenants.new")
            .map_err(|error| format!("renaming the configuration: {error:?}"))?;
    }
    third_boot(disk, &backing)?;

    let mut volume = vfs_disk::open(&backing)?;
    let owners = vfs_disk::owners(&mut volume)?;
    for (path, owner) in [
        ("/tenants/web", WEB),
        ("/tenants/web/boots", WEB),
        ("/tenants/web/work", WEB),
        ("/tenants/cache", CACHE),
        ("/manager/tenants.conf", 0),
    ] {
        if !owners.contains(&(path.to_owned(), owner)) {
            return Err(format!("expected {path} of owner {owner}: {owners:?}").into());
        }
    }
    let boots = vfs_disk::tree(&mut volume)?
        .into_iter()
        .find(|(path, _)| path == "/tenants/web/boots")
        .and_then(|(_, bytes)| bytes)
        .ok_or("web's start count is missing")?;
    if boots != b"00000003" {
        return Err(format!("web's start count {boots:?}").into());
    }
    let nova_abi::storage::data_volume::DataVolume::V2(volume) = &mut volume else {
        return Err("expected a version-2 volume".into());
    };
    volume
        .check(|_, _| {})
        .map_err(|error| format!("invalid version-2 volume: {error:?}"))?;
    let web = volume
        .quota(WEB)
        .map_err(|error| format!("quota of web: {error:?}"))?;
    // The namespace, the start count and the 16 KiB work file.
    if (web.guarantee, web.limit, web.record_limit, web.records) != (16, 64, 8, 3) || web.used < 5 {
        return Err(format!("web quota {web:?}").into());
    }
    println!(
        "Manager: web started 3 times with its records, db was destroyed with its records, and cache took owner {CACHE}; first boot {first}."
    );
    Ok(())
}

/// Run `command` at the manager's prompt and return its output: the
/// prompts seen so far are `prompts`.
fn manager(guest: &mut Guest, command: &str, prompts: &mut usize) -> Result<String> {
    let output = guest.command_at_prompt(MANAGER, format!("{command}\r").as_bytes(), *prompts)?;
    *prompts += 1;
    Ok(output)
}

/// Wait until the trace holds `text` `count` times.
fn wait_for(guest: &mut Guest, text: &str, count: usize) -> Result<String> {
    guest.prompt_text(text, count)
}

fn expect(output: &str, text: &str, log: &Path) -> Result<()> {
    if output.contains(text) {
        Ok(())
    } else {
        Err(format!("expected {text:?} in {output:?}. See {}", log.display()).into())
    }
}

fn boot(disk: &Path, backing: &Path, case: &str) -> Result<Guest> {
    let mut command = crate::qemu(disk, 128)?;
    crate::storage::attach_vfs(&mut command, backing)?;
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    guest.deadline = Instant::now() + Duration::from_secs(300);
    guest.prompt(1)?;
    Ok(guest)
}

/// Start the manager and return its start report.
fn start(guest: &mut Guest, prompts: &mut usize) -> Result<String> {
    guest.send(b"run manager\r")?;
    let trace = wait_for(guest, MANAGER, 1)?;
    *prompts = 1;
    Ok(trace)
}

fn stop(guest: &mut Guest, prompts: &mut usize) -> Result<()> {
    guest.send(b"quit\r")?;
    let trace = guest.prompt(2)?;
    expect(&trace, "Manager stopped.", &guest.log)?;
    *prompts = 0;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    if trace.contains("FAILED") {
        return Err(format!("a task failed. See {}", guest.log.display()).into());
    }
    Ok(())
}

fn first_boot(disk: &Path, backing: &Path) -> Result<String> {
    let mut guest = boot(disk, backing, "manager-1")?;
    let mut prompts = 0;
    let trace = start(&mut guest, &mut prompts)?;
    let log = guest.log.clone();
    expect(&trace, "Manager: 0 of 0 tenants started", &log)?;
    let output = manager(&mut guest, "capacity 400 40000", &mut prompts)?;
    expect(&output, "I/O capacity set and saved.", &log)?;
    let output = manager(
        &mut guest,
        "create web workload frames=48:256 cpu=10000:30000 blocks=16:64 records=8 io=4:0",
        &mut prompts,
    )?;
    expect(&output, "Tenant web created and saved.", &log)?;
    expect(
        &output,
        "Tenant web started: owner 1000, package workload",
        &log,
    )?;
    let output = manager(
        &mut guest,
        "create db workload frames=32:128 cpu=5000:20000 blocks=8:32",
        &mut prompts,
    )?;
    expect(&output, "Tenant db started: owner 1001", &log)?;
    for (command, refusal) in [
        ("create web workload", "Refused: the tenant exists."),
        (
            "create bad/name workload",
            "Refused: the tenant name is invalid.",
        ),
        (
            "create spare missing",
            "Refused: the kernel refused the tenant.",
        ),
        (
            "create big workload cpu=99000000:99000000",
            "Refused: the kernel refused the tenant.",
        ),
        (
            "create odd workload speed=9",
            "Refused: a setting is invalid.",
        ),
        (
            "set web cpu=90000000:90000000",
            "Refused: the kernel refused the setting.",
        ),
        ("set nobody cpu=1:2", "Refused: no such tenant."),
        ("destroy nobody", "Refused: no such tenant."),
    ] {
        let output = manager(&mut guest, command, &mut prompts)?;
        expect(&output, refusal, &log)?;
    }
    let output = manager(&mut guest, "set web cpu=10000:20000", &mut prompts)?;
    expect(&output, "Tenant web changed and saved.", &log)?;
    wait_for(&mut guest, "Workload web: start 1.", 1)?;
    wait_for(&mut guest, "Workload db: start 1.", 1)?;
    let output = manager(&mut guest, "usage", &mut prompts)?;
    let web = usage(&output, "web").map_err(|error| format!("{error}. See {}", log.display()))?;
    let db = usage(&output, "db").map_err(|error| format!("{error}. See {}", log.display()))?;
    // The namespace, the start count and four blocks of work for each.
    if web.tasks != 1 || db.tasks != 1 || web.records != 3 || db.records != 3 || web.blocks < 5 {
        return Err(format!("usage {web:?} {db:?}. See {}", log.display()).into());
    }
    if web.frames == 0 || web.cpu_us == 0 || web.requests == 0 || web.sectors == 0 {
        return Err(format!("web used nothing: {web:?}. See {}", log.display()).into());
    }
    let output = manager(&mut guest, "list", &mut prompts)?;
    expect(&output, "Tenant web package=workload owner=1000", &log)?;
    if output.contains("big") || output.contains("spare") {
        return Err(format!("a refused tenant was kept. See {}", log.display()).into());
    }
    stop(&mut guest, &mut prompts)?;
    Ok(format!(
        "web used {} frames, {} us of CPU, {} blocks and {} requests",
        web.frames, web.cpu_us, web.blocks, web.requests
    ))
}

fn second_boot(disk: &Path, backing: &Path) -> Result<()> {
    let mut guest = boot(disk, backing, "manager-2")?;
    let mut prompts = 0;
    let trace = start(&mut guest, &mut prompts)?;
    let log = guest.log.clone();
    for text in [
        "Tenant web started: owner 1000, package workload",
        "Tenant db started: owner 1001, package workload",
        "Manager: 2 of 2 tenants started",
    ] {
        expect(&trace, text, &log)?;
    }
    wait_for(&mut guest, "Workload web: start 2.", 1)?;
    wait_for(&mut guest, "Workload db: start 2.", 1)?;
    let output = manager(&mut guest, "list", &mut prompts)?;
    expect(
        &output,
        "Tenant web package=workload owner=1000 frames=48:256 cpu=10000:20000 blocks=16:64 io=4:0 records=8 running",
        &log,
    )?;
    let output = manager(&mut guest, "usage", &mut prompts)?;
    let db = usage(&output, "db").map_err(|error| format!("{error}. See {}", log.display()))?;
    if db.records != 3 {
        return Err(format!("db kept {db:?}. See {}", log.display()).into());
    }
    let output = manager(&mut guest, "destroy db", &mut prompts)?;
    expect(
        &output,
        "Tenant db destroyed: 1 tasks cancelled, 3 records removed.",
        &log,
    )?;
    let output = manager(&mut guest, "usage", &mut prompts)?;
    if output.contains("Usage db") {
        return Err(format!("db still reports usage. See {}", log.display()).into());
    }
    stop(&mut guest, &mut prompts)
}

fn third_boot(disk: &Path, backing: &Path) -> Result<()> {
    let mut guest = boot(disk, backing, "manager-3")?;
    let mut prompts = 0;
    let trace = start(&mut guest, &mut prompts)?;
    let log = guest.log.clone();
    expect(&trace, "Manager: 1 of 1 tenants started", &log)?;
    if trace.contains("Tenant db") {
        return Err(format!("db started again. See {}", log.display()).into());
    }
    wait_for(&mut guest, "Workload web: start 3.", 1)?;
    // Owners are never reused: db's went with it.
    let output = manager(
        &mut guest,
        "create cache workload frames=32:128",
        &mut prompts,
    )?;
    expect(&output, "Tenant cache started: owner 1002", &log)?;
    wait_for(&mut guest, "Workload cache: start 1.", 1)?;
    stop(&mut guest, &mut prompts)
}

#[derive(Debug, Default)]
struct Usage {
    tasks: u64,
    frames: u64,
    cpu_us: u64,
    blocks: u64,
    records: u64,
    requests: u64,
    sectors: u64,
}

/// Parse "Usage NAME: tasks T, frames F, cpu C us, blocks B, records R, io
/// Q requests S sectors."
fn usage(output: &str, name: &str) -> Result<Usage> {
    let prefix = format!("Usage {name}: ");
    let line = output
        .lines()
        .find_map(|line| line.trim().strip_prefix(&prefix))
        .ok_or_else(|| format!("no usage of {name}"))?;
    let numbers: Vec<u64> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [tasks, frames, cpu_us, blocks, records, requests, sectors] = numbers[..] else {
        return Err(format!("unexpected usage line {line:?}").into());
    };
    Ok(Usage {
        tasks,
        frames,
        cpu_us,
        blocks,
        records,
        requests,
        sectors,
    })
}

/// The manager's configuration on the volume.
fn configuration(backing: &Path) -> Result<String> {
    let mut volume = vfs_disk::open(backing)?;
    let bytes = vfs_disk::tree(&mut volume)?
        .into_iter()
        .find(|(path, _)| path == "/manager/tenants.conf")
        .and_then(|(_, bytes)| bytes)
        .ok_or("the configuration is missing")?;
    Ok(String::from_utf8(bytes)?)
}
