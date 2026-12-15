//! Milestone 130: disk I/O guarantees and limits (ADR 0130). On one CPU, the
//! domain supervisor measures the victim and the adversary's four writers
//! alone, gives the adversary 70% of the CPU, and runs both: without disk
//! I/O settings the adversary takes the device. It then states the device's
//! capacity as three quarters of the adversary's rate, guarantees the victim
//! half of it, and runs both again: the victim must reach its guarantee in
//! requests and sectors. A third tenant limited to an eighth of the capacity
//! must not pass its limit in any period.

use std::{path::Path, time::SystemTime};

use super::{Guest, Scratch};
use crate::Result;
use crate::vfs_disk::{self, Format, Version};

const VOLUME_BYTES: u64 = 4 << 20;

pub fn test(disk: &Path) -> Result<()> {
    run(disk, false, false)
}

pub(super) fn run(disk: &Path, periods: bool, wall: bool) -> Result<()> {
    run_case(
        disk,
        periods,
        wall,
        if wall { "disk-wall" } else { "disk-io" },
    )
}

pub(super) fn run_case(disk: &Path, periods: bool, wall: bool, case: &str) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("disk-io-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(VOLUME_BYTES))?;
    let mut command = crate::qemu(disk, 128)?;
    // Use the guest instruction clock on this single-CPU workload so host
    // descheduling between calibration and competition does not consume a budget.
    if !wall {
        command.args(["-icount", "shift=2,align=off,sleep=off"]);
    }
    crate::storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    guest.deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    guest.prompt(1)?;
    let trace = guest.command(b"run io\r", 1)?;
    if periods {
        let line = trace
            .lines()
            .find(|line| line.starts_with("Disk I/O result: "))
            .ok_or("missing rates")?;
        super::periods::disk(&trace, parse(line)?.guarantee)?;
    }
    let summary =
        verify(&trace).map_err(|error| format!("{error}. See {}", guest.log.display()))?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    println!("{summary}");
    Ok(())
}

/// The pairs of the scenario's result line, requests then sectors per
/// period.
#[derive(Debug, Default)]
struct Result130 {
    capacity: [u64; 2],
    starved: [u64; 2],
    guarantee: [u64; 2],
    kept: [u64; 2],
    held: [u64; 2],
    limit: [u64; 2],
    peak: [u64; 2],
}

fn parse(line: &str) -> Result<Result130> {
    let body = line
        .strip_prefix("Disk I/O result: ")
        .and_then(|body| body.strip_suffix("; refused 7."))
        .ok_or("an unexpected result line")?;
    let mut result = Result130::default();
    for part in body.split("; ") {
        let mut words = part.split(' ');
        let name = words.next().ok_or("an empty result")?;
        let pair = [
            words.next().ok_or("a missing value")?.parse()?,
            words.next().ok_or("a missing value")?.parse()?,
        ];
        *match name {
            "capacity" => &mut result.capacity,
            "starved" => &mut result.starved,
            "guarantee" => &mut result.guarantee,
            "kept" => &mut result.kept,
            "held" => &mut result.held,
            "limit" => &mut result.limit,
            "peak" => &mut result.peak,
            _ => return Err(format!("an unknown result {name}").into()),
        } = pair;
    }
    Ok(result)
}

/// Check the scenario's result and return the host's summary.
fn verify(trace: &str) -> Result<String> {
    if !trace.contains("Disk I/O completed.") || trace.contains("FAILED") {
        return Err("the scenario failed".into());
    }
    let line = trace
        .lines()
        .map(str::trim_end)
        .find(|line| line.starts_with("Disk I/O result: "))
        .ok_or("missing result line")?;
    let result = parse(line)?;
    for expected in [
        format!(
            "Domain disk I/O: capacity {} requests per period",
            result.capacity[0]
        ),
        format!(
            "Domain disk I/O: capacity {} sectors per period",
            result.capacity[1]
        ),
        format!(
            "Domain disk I/O: id=2 requests guarantee={} limit=0",
            result.guarantee[0]
        ),
        format!(
            "Domain disk I/O: id=2 sectors guarantee={} limit=0",
            result.guarantee[1]
        ),
        format!(
            "Domain disk I/O: id=4 requests guarantee=0 limit={}",
            result.limit[0]
        ),
        format!(
            "Domain disk I/O: id=4 sectors guarantee=0 limit={}",
            result.limit[1]
        ),
    ] {
        if !trace.lines().any(|line| line.trim_end() == expected) {
            return Err(format!("missing line {expected:?}").into());
        }
    }
    let waited: u64 = trace
        .lines()
        .find_map(|line| {
            line.trim_end()
                .strip_prefix("Disk I/O: calls waited for a period ")
        })
        .and_then(|rest| rest.strip_suffix(" times."))
        .ok_or("missing throttle report")?
        .parse()?;
    // The adversary's harm without settings, the guarantee with them.
    if result.guarantee[0] == 0 || result.starved[0] >= result.guarantee[0] {
        return Err(format!("the victim was not starved without settings: {result:?}").into());
    }
    if (0..2).any(|unit| result.kept[unit] < result.guarantee[unit]) {
        return Err(format!("the victim missed its guarantee: {result:?}").into());
    }
    if result.peak[0] > result.limit[0] || result.peak[1] > result.limit[1] {
        return Err(format!("the capped tenant passed its limit: {result:?}").into());
    }
    if waited == 0 {
        return Err("no call waited for a period".into());
    }
    Ok(format!(
        "Disk I/O: capacity {} requests and {} sectors per period; the victim made {} and {} without settings and {} and {} with a guarantee of {} and {}, against the adversary's {} and {}; the capped tenant peaked at {} and {} with configured limits of {} and {}; calls waited {waited} times.",
        result.capacity[0],
        result.capacity[1],
        result.starved[0],
        result.starved[1],
        result.kept[0],
        result.kept[1],
        result.guarantee[0],
        result.guarantee[1],
        result.held[0],
        result.held[1],
        result.peak[0],
        result.peak[1],
        result.limit[0],
        result.limit[1],
    ))
}

pub fn reopen(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("cold-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(VOLUME_BYTES))?;
    for mode in ["written", "verified"] {
        let mut command = crate::qemu(disk, 128)?;
        crate::storage::attach_vfs(&mut command, &backing)?;
        let mut guest = Guest::start_configured(command, disk, mode, false)?;
        guest.deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
        guest.prompt(1)?;
        let trace = guest.command(b"run io\r", 1)?;
        if !trace.contains(&format!("Cold I/O: 409600 bytes {mode}, 96 calls,"))
            || !trace.contains("Peer I/O: 409600 bytes written, 96 calls,")
            || !trace.contains("Disk I/O completed.")
            || trace.contains("FAILED")
        {
            return Err(format!("cold {mode} failed: {}", guest.log.display()).into());
        }
        let cold = super::domains::numbers_after(&trace, "Cold window: ")?;
        let peer = super::domains::numbers_after(&trace, "Peer window: ")?;
        match (&cold[..], &peer[..]) {
            ([a, b], [c, d]) if a.max(c) < b.min(d) => {}
            _ => return Err(format!("no overlapping I/O progress: {cold:?} {peer:?}").into()),
        }
        guest.send(b"halt\r")?;
        guest.exit(59)?;
        let mut volume = vfs_disk::open(&backing)?;
        let files = vfs_disk::tree(&mut volume)?;
        for (tenant, seed) in [
            ("cold", 0),
            ("other", if mode == "written" { 0xa5 } else { 0x5a }),
        ] {
            let path = format!("/tenants/{tenant}/pattern");
            let data = files
                .iter()
                .find(|(p, _)| p == &path)
                .and_then(|(_, bytes)| bytes.as_ref())
                .ok_or("missing pattern")?;
            let expected = (0..96usize).flat_map(|n| {
                (0..[512, 4096, 8192][n % 3]).map(move |i| ((i * 37) ^ n) as u8 ^ seed)
            });
            if data.iter().copied().ne(expected) {
                return Err(format!("V2 readback mismatch for {tenant}").into());
            }
        }
    }
    Ok(())
}
