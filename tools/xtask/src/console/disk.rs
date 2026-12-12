//! Milestone 129: disk space guarantees and quotas (ADR 0129). The domain
//! supervisor binds three tenants to a small version-2 volume, guarantees
//! the victim 64 blocks, limits another tenant to 64 blocks and 4 records,
//! and lets a third fill the volume. The capped tenant must stop at its
//! limits, the filler must find the volume full, and the victim's
//! subdomain must then write the whole guarantee. The host checks the
//! volume and the quota records it keeps.

use std::{path::Path, time::SystemTime};

use super::{Guest, Scratch};
use crate::Result;
use crate::vfs_disk::{self, Format, Version};

/// A small volume, so that the filler's 512-byte writes fill it quickly.
const VOLUME_BYTES: u64 = 2 << 20;

pub fn test(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("disk-quotas-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(VOLUME_BYTES))?;
    let mut command = crate::qemu(disk, 128)?;
    crate::storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "disk-quotas", false)?;
    guest.deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
    guest.prompt(1)?;
    let trace = guest.command(b"run disk\r", 1)?;
    let filled = verify(&trace).map_err(|error| format!("{error}. See {}", guest.log.display()))?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    let mut volume = vfs_disk::open(&backing)?;
    let owners = vfs_disk::owners(&mut volume)?;
    let nova_abi::storage::data_volume::DataVolume::V2(volume) = &mut volume else {
        return Err("expected a version-2 volume".into());
    };
    volume
        .check(|_, _| {})
        .map_err(|error| format!("invalid version-2 volume: {error:?}"))?;
    let quota = |volume: &mut nova_abi::storage::v2::Volume<'_, _>, owner| {
        volume
            .quota(owner)
            .map_err(|error| format!("quota of {owner}: {error:?}"))
    };
    let victim = quota(volume, 301)?;
    let capped = quota(volume, 302)?;
    let filler = quota(volume, 303)?;
    if capped.guarantee != 0 || volume.reserved_blocks() != victim.reservation() {
        return Err("a refused disk guarantee changed the reservation".into());
    }
    if victim.guarantee != 64 || victim.used < 64 || victim.records != 2 {
        return Err(format!("victim quota {victim:?}").into());
    }
    if (
        capped.limit,
        capped.used,
        capped.record_limit,
        capped.records,
    ) != (64, 64, 4, 4)
    {
        return Err(format!("capped quota {capped:?}").into());
    }
    // The filler's directory, its nested namespace's and its file.
    if filler.used != filled || filler.records != 3 {
        return Err(format!(
            "filler quota {filler:?}, {filled} blocks reported; owners {owners:?}"
        )
        .into());
    }
    let free = volume.free_blocks();
    let reserved = volume.reserved_blocks();
    println!(
        "Disk quotas: the filler took {filled} blocks, the capped tenant stopped at 64 blocks and 4 records, and the victim wrote its 64 guaranteed blocks; {free} blocks free, {reserved} reserved."
    );
    Ok(())
}

/// Check the scenario's lines and return the blocks the filler took.
fn verify(trace: &str) -> Result<u64> {
    if !trace.contains("Disk quotas completed.") || trace.contains("FAILED") {
        return Err("the scenario failed".into());
    }
    for line in [
        "Disk capped: stopped at 64 blocks and 4 records.",
        "Disk victim: wrote 64 guaranteed blocks.",
        "Domain disk: id=2 owner=301 blocks guarantee=64 limit=0",
        "Domain disk: id=3 owner=302 blocks guarantee=0 limit=64",
        "Domain disk: id=3 owner=302 records guarantee=0 limit=4",
    ] {
        if !trace.lines().any(|found| found.trim_end() == line) {
            return Err(format!("missing line {line:?}").into());
        }
    }
    let whole: u64 = trace
        .lines()
        .find_map(|line| line.trim_end().strip_prefix("Disk filler: took "))
        .and_then(|rest| rest.strip_suffix(" blocks."))
        .ok_or("missing filler line")?
        .parse()?;
    let summary = trace
        .lines()
        .find(|line| line.starts_with("Disk quotas: "))
        .ok_or("missing summary")?
        .trim_end();
    let filled: u64 = summary
        .split_once("the filler took ")
        .and_then(|(_, rest)| rest.split_once(' '))
        .ok_or("missing filler usage")?
        .0
        .parse()?;
    // The filler's last write may have started a block it did not finish.
    if !(whole..=whole + 1).contains(&filled) || !summary.ends_with("9 settings refused.") {
        return Err(format!("unexpected summary {summary:?} after {whole} whole blocks").into());
    }
    if filled < 100 {
        return Err(format!("the filler took only {filled} blocks").into());
    }
    Ok(filled)
}
