//! Manager lifecycle, publication and teardown (ADRs 0131, 0133 and 0134).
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

    idle_manager(disk, &backing)?;
    let first = first_boot(disk, &backing)?;
    let config = configuration(&backing)?;
    let expected = [
        "nova-tenants 1",
        "owners 1002",
        "capacity 400 40000",
        "tenant web package=workload owner=1000 frames=48:256 cpu=10000:20000 blocks=16:64 io=4:0 records=8",
        "tenant db package=workload owner=1001 frames=32:128 cpu=5000:20000 blocks=8:32",
        "",
    ].join("\n");
    if config != expected {
        return Err(format!("unexpected configuration:\n{config}").into());
    }
    {
        // A refused tenant leaves no directory, and so no record of the
        // owner it was offered.
        let mut volume = vfs_disk::open(&backing)?;
        if volume.quota(CACHE).map_err(|e| format!("{e:?}"))?
            != nova_abi::storage::v2::Quota::default()
        {
            return Err("refused tenant retained a quota".into());
        }
        let owners = vfs_disk::owners(&mut volume)?;
        if owners.iter().any(|(path, owner)| {
            *owner == CACHE
                || path.starts_with("/tenants/spare")
                || path.starts_with("/tenants/big")
        }) {
            return Err(format!("a refused tenant left records: {owners:?}").into());
        }
    }
    let before = capacity(&backing, &[WEB, DB])?;
    interrupted_cleanup(disk, &backing)?;
    recovery(disk, &backing, &config)?;
    second_boot(disk, &backing)?;
    let released = capacity(&backing, &[WEB])?;
    if released < before + 40 {
        return Err(format!("insufficient release {before} -> {released}").into());
    }
    let config = configuration(&backing)?;
    if config.contains("tenant db") || !config.contains("tenant web") {
        return Err(format!("db was not removed from the configuration:\n{config}").into());
    }
    {
        let mut volume = vfs_disk::open(&backing)?;
        let quota = volume.quota(DB).map_err(|e| format!("{e:?}"))?;
        if quota != nova_abi::storage::v2::Quota::default() {
            return Err(format!("owner {DB} survived destroy: {quota:?}").into());
        }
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
        let backup = volume
            .lookup(["manager", "tenants.new"])
            .map_err(|e| format!("{e:?}"))?;
        volume.remove(backup.id).map_err(|e| format!("{e:?}"))?;
        volume
            .rename(file.id, directory.id, "tenants.new")
            .map_err(|error| format!("renaming the configuration: {error:?}"))?;
    }
    // Reproduce a historical empty owner left behind by the old manager.
    {
        let mut volume = vfs_disk::open_writable(&backing)?;
        volume.set_quota(DB, 8, 32).map_err(|e| format!("{e:?}"))?;
    }
    third_boot(disk, &backing)?;
    capacity(&backing, &[WEB, CACHE])?;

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

/// Exercise replacement-only recovery twice on an isolated copy. A nonempty
/// directory at the staging path forces a real VFS error before provisioning.
fn recovery(disk: &Path, original: &Path, config: &str) -> Result<()> {
    use nova_abi::storage::data::Kind;
    let copy = original.with_extension("recovery.img");
    let _scratch = Scratch::new(&copy);
    std::fs::copy(original, &copy)?;
    let invalid = "tenant low package=workload owner=1003 weight=0\ntenant high package=workload owner=1004 weight=10001\n";
    let expected = format!("{config}{invalid}");
    {
        let mut volume = vfs_disk::open_writable(&copy)?;
        let parent = volume.lookup(["manager"]).map_err(|e| format!("{e:?}"))?.id;
        let file = volume
            .lookup(["manager", "tenants.conf"])
            .map_err(|e| format!("{e:?}"))?
            .id;
        let n = volume
            .write_at(file, config.len() as u64, invalid.as_bytes())
            .map_err(|e| format!("{e:?}"))?;
        if n != invalid.len() {
            return Err("short recovery fixture".into());
        }
        volume
            .rename(file, parent, "tenants.new")
            .map_err(|e| format!("{e:?}"))?;
        let stage = volume
            .lookup(["manager", "tenants.tmp"])
            .map_err(|e| format!("{e:?}"))?;
        volume.remove(stage.id).map_err(|e| format!("{e:?}"))?;
        volume
            .create_owned(parent, "pending", Kind::Directory, CACHE)
            .map_err(|e| format!("{e:?}"))?;
        let blocked = volume
            .create(parent, "tenants.tmp", Kind::Directory)
            .map_err(|e| format!("{e:?}"))?;
        volume
            .create(blocked, "keep", Kind::File)
            .map_err(|e| format!("{e:?}"))?;
    }
    for case in ["manager-interrupt", "manager-retry"] {
        let mut guest = boot(disk, &copy, case)?;
        let mut prompts = 0;
        let trace = start(&mut guest, &mut prompts)?;
        if trace.matches("CPU weight must be in 1..=10000.").count() != 2 {
            return Err("bad weight diagnostics on restore".into());
        }
        expect(&trace, "Manager: 2 of 2 tenants started", &guest.log)?;
        for command in [
            "create extra workload blocks=20:32",
            "set web frames=64:192",
            "capacity 500 50000",
        ] {
            let output = manager(&mut guest, command, &mut prompts)?;
            expect(
                &output,
                "Refused: the old staging file cannot be removed.",
                &guest.log,
            )?;
        }
        let output = manager(&mut guest, "list", &mut prompts)?;
        expect(&output, "Live web frames=48:256 weight=100", &guest.log)?;
        if output.contains("Tenant extra") {
            return Err("failed create was retained".into());
        }
        if case == "manager-interrupt" {
            guest.child.kill()?;
            let status = guest.child.wait()?;
            println!("Interrupted QEMU after recovery: {status}");
        } else {
            stop(&mut guest, &mut prompts)?;
        }
        drop(guest);
        if configuration(&copy)? != expected {
            return Err("recovery changed configuration bytes".into());
        }
        capacity(&copy, &[WEB, DB])?;
        let mut volume = vfs_disk::open(&copy)?;
        if vfs_disk::owners(&mut volume)?
            .iter()
            .any(|(path, owner)| *owner >= CACHE || path.starts_with("/tenants/extra"))
        {
            return Err("failed provisioning left tenant records".into());
        }
    }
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
    stop_mode(guest, prompts, false)
}
fn stop_mode(guest: &mut Guest, prompts: &mut usize, server: bool) -> Result<()> {
    guest.send(b"quit\r")?;
    let trace = guest.prompt(2)?;
    expect(&trace, "Manager stopped.", &guest.log)?;
    *prompts = 0;
    guest.send(b"halt\r")?;
    if server {
        guest.prompt_text("Halting NovaOS.", 1)?;
        guest.send(b"\x01x")?;
        guest.exit(0)?;
    } else {
        guest.exit(59)?;
    }
    if trace.contains("FAILED") {
        return Err(format!("a task failed. See {}", guest.log.display()).into());
    }
    Ok(())
}

fn idle_manager(disk: &Path, backing: &Path) -> Result<()> {
    let mut guest = boot(disk, backing, "manager-idle")?;
    let mut prompts = 0;
    let trace = start(&mut guest, &mut prompts)?;
    expect(&trace, "Manager: 0 of 0 tenants started", &guest.log)?;
    std::thread::sleep(Duration::from_secs(10));
    let response = manager(&mut guest, "list", &mut prompts)?;
    expect(&response, "No tenants.", &guest.log)?;
    let trace = guest.command(b"quit\r", 1)?;
    expect(&trace, "Manager stopped.", &guest.log)?;
    let values = super::domains::numbers_after(&trace, "CPU time: tasks were charged ")?;
    let [charged, 0, 0, 0, elapsed, ..] = values[..] else {
        return Err("idle manager accounting".into());
    };
    let rolls = super::domains::numbers_after(&trace, "CPU limits: ")?;
    if elapsed < 5_000_000 || charged > elapsed / 10 || rolls.first().copied().unwrap_or(0) < 40 {
        return Err(
            format!("idle manager charged {charged}/{elapsed} us, periods {rolls:?}").into(),
        );
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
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
    for command in [
        "create bad workload weight=0",
        "create bad workload weight=10001",
        "set web weight=0",
        "set web weight=10001",
    ] {
        let output = manager(&mut guest, command, &mut prompts)?;
        expect(&output, "CPU weight must be in 1..=10000.", &log)?;
        expect(&output, "Refused:", &log)?;
    }
    wait_for(&mut guest, "Workload web: start 1.", 1)?;
    // Exercise refusal after loading a pending package and rotating the
    // candidate names. A leaked slot would eventually exhaust the table.
    for _ in 0..10 {
        let output = manager(
            &mut guest,
            "create big workload blocks=999999:0",
            &mut prompts,
        )?;
        expect(&output, "Domain package: task=", &log)?;
        expect(&output, "Refused: the kernel refused the tenant.", &log)?;
    }
    for settings in [
        "frames=300:200",
        "frames=64:192 cpu=90000000:90000000",
        "frames=64:192 blocks=90:64",
        "frames=64:192 records=1",
        "frames=64:192 io=401:0",
        "frames=64:192 sectors=40001:0",
    ] {
        let output = manager(&mut guest, &format!("set web {settings}"), &mut prompts)?;
        expect(&output, "Refused: the kernel refused the setting.", &log)?;
        let output = manager(&mut guest, "list", &mut prompts)?;
        expect(&output, "Live web frames=48:256 weight=100", &log)?;
        expect(
            &output,
            "Tenant web package=workload owner=1000 frames=48:256",
            &log,
        )?;
    }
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
    if std::fs::read_to_string(&log)?.contains("Workload big:") {
        return Err("pending workload ran before commit".into());
    }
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
    expect(&output, "Live web frames=48:256 weight=100", &log)?;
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
    for weight in [1, 10000] {
        let output = manager(&mut guest, &format!("set db weight={weight}"), &mut prompts)?;
        expect(&output, "Tenant db changed and saved.", &log)?;
        let output = manager(&mut guest, "list", &mut prompts)?;
        expect(
            &output,
            &format!("Live db frames=32:128 weight={weight}\r"),
            &log,
        )?;
    }
    for (command, expected) in [
        ("set db sectors=10:0", "Tenant db changed and saved."),
        (
            "capacity 3 40000",
            "Refused: the kernel refused the capacity.",
        ),
        (
            "capacity 500 9",
            "Refused: the kernel refused the capacity.",
        ),
        (
            "set db io=397:0",
            "Refused: the kernel refused the setting.",
        ),
    ] {
        let output = manager(&mut guest, command, &mut prompts)?;
        expect(&output, expected, &log)?;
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
    let output = manager(&mut guest, "reconcile 1000", &mut prompts)?;
    expect(&output, "Refused: owner is active", &log)?;
    for _ in 0..2 {
        let output = manager(&mut guest, "reconcile 1001", &mut prompts)?;
        expect(
            &output,
            "Owner 1001: no records or reservation remain.",
            &log,
        )?;
    }
    // Owners are never reused: db's went with it.
    let output = manager(
        &mut guest,
        "create cache workload frames=32:128 blocks=8:32",
        &mut prompts,
    )?;
    expect(&output, "Tenant cache started: owner 1002", &log)?;
    wait_for(&mut guest, "Workload cache: start 1.", 1)?;
    for owner in CACHE + 1..=CACHE + 3 {
        let out = manager(
            &mut guest,
            "create churn workload blocks=8:32 records=8",
            &mut prompts,
        )?;
        expect(&out, &format!("Tenant churn started: owner {owner}"), &log)?;
        let out = manager(&mut guest, "destroy churn", &mut prompts)?;
        expect(&out, "Tenant churn destroyed:", &log)?;
    }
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
/// Read counters from a reopened volume independently of the manager.
fn capacity(backing: &Path, owners: &[u64]) -> Result<u64> {
    let mut disk = vfs_disk::open(backing)?;
    let nova_abi::storage::data_volume::DataVolume::V2(v) = &mut disk else {
        return Err("expected v2".into());
    };
    v.check(|_, _| {})
        .map_err(|e| format!("volume check: {e:?}"))?;
    let mut sum = 0;
    for owner in WEB..=CACHE + 3 {
        let quota = v.quota(owner).map_err(|e| format!("{e:?}"))?;
        if owners.contains(&owner) {
            if quota.guarantee != if owner == WEB { 16 } else { 8 } {
                return Err(format!("unexpected guarantee for {owner}: {quota:?}").into());
            }
            sum += quota.reservation();
        } else if quota != Default::default() {
            return Err(format!("unexpected quota for {owner}: {quota:?}").into());
        }
    }
    if v.reserved_blocks() != sum {
        return Err("inconsistent reservation total".into());
    }
    let available = v
        .free_blocks()
        .checked_sub(sum + nova_abi::storage::v2::RESERVED_BLOCKS)
        .ok_or("overcommitted volume")?;
    println!("Manager volume: owners {owners:?}, reserved {sum}, available {available} blocks.");
    Ok(available)
}

fn interrupted_cleanup(disk: &Path, original: &Path) -> Result<()> {
    use nova_abi::storage::data::Kind;
    let copy = original.with_extension("cleanup.img");
    let _scratch = Scratch::new(&copy);
    std::fs::copy(original, &copy)?;
    let foreign = {
        let mut v = vfs_disk::open_writable(&copy)?;
        let mut dir = v
            .lookup(["tenants", "db"])
            .map_err(|e| format!("{e:?}"))?
            .id;
        for _ in 0..55 {
            dir = v
                .create_owned(dir, "d", Kind::Directory, DB)
                .map_err(|e| format!("{e:?}"))?;
        }
        let id = v
            .create_owned(dir, "x", Kind::File, 0)
            .map_err(|e| format!("{e:?}"))?;
        v.write_at(id, 0, b"retain").map_err(|e| format!("{e:?}"))?;
        id
    };
    let mut prompts = 0;
    for (i, case) in ["cleanup-stop", "cleanup-retry"].into_iter().enumerate() {
        let mut guest = boot(disk, &copy, case)?;
        let trace = start(&mut guest, &mut prompts)?;
        if i == 0 {
            let out = manager(&mut guest, "destroy db", &mut prompts)?;
            expect(&out, "Cleanup pending: db owner 1001.", &guest.log)?;
        } else {
            expect(&trace, "Manager: 1 of 1 tenants started", &guest.log)?;
            if trace.contains("Tenant db started") {
                return Err("destroyed tenant restarted".into());
            }
        }
        let out = manager(&mut guest, "retry", &mut prompts)?;
        expect(&out, "cleanup pending, check owner", &guest.log)?;
        let out = manager(&mut guest, "reconcile 1001", &mut prompts)?;
        expect(&out, "cleanup pending, use retry", &guest.log)?;
        wait_for(&mut guest, &format!("Workload web: start {}.", i + 2), 1)?;
        guest.child.kill()?;
        println!("Interrupted cleanup: {}", guest.child.wait()?);
        drop(guest);
        let config = configuration(&copy)?;
        if !config.lines().any(|line| line == "cleanup db 1001") || config.contains("tenant db ") {
            return Err("missing removal intent".into());
        }
        capacity(&copy, &[WEB, DB])?;
    }
    {
        // An operator moves the ambiguous record to safety.
        let mut v = vfs_disk::open_writable(&copy)?;
        let mut data = [0; 6];
        if v.read_at(foreign, 0, &mut data)
            .map_err(|e| format!("{e:?}"))?
            != 6
            || &data != b"retain"
        {
            return Err("foreign data changed".into());
        }
        v.rename(foreign, 0, "retained")
            .map_err(|e| format!("{e:?}"))?;
    }
    let mut guest = boot(disk, &copy, "cleanup-finish")?;
    let trace = start(&mut guest, &mut prompts)?;
    expect(&trace, "Tenant db destroyed:", &guest.log)?;
    wait_for(&mut guest, "Workload web: start 4.", 1)?;
    stop(&mut guest, &mut prompts)?;
    capacity(&copy, &[WEB])?;
    if configuration(&copy)?.contains("cleanup ") {
        return Err("cleanup marker survived".into());
    }
    Ok(())
}

mod scale;
pub use scale::test as test_scale;
pub fn test_server(disk: &Path) -> Result<()> {
    scale::run(disk, true)
}
