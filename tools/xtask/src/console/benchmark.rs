//! Dedicated measurement image. Keep the data files numeric and separate
//! from the serial log. Never include a tenant name or a user buffer.
use super::{Guest, Scratch};
use crate::{
    Result, storage,
    vfs_disk::{self, Format, Version},
};
use std::{
    fmt::Write,
    path::Path,
    time::{Duration, Instant},
};

pub fn benchmark(disk: &Path) -> Result<()> {
    let mut domains = String::from(
        "cpus,load,trial,domain,dequeues,runnable_ns,selection_ns,cpu_throttles,reserved_periods,unused_reservation_ns\n",
    );
    let mut csv = String::from(
        "cpus,load,trial,enabled,elapsed_ns,neighbor_cpu_ns,neighbor_io,metric,n,p50_ns,p95_ns,p99_ns,max_ns,p999_ns\n",
    );
    for cpus in [1, 4, 16] {
        let path = disk.with_extension(format!("bench-{cpus}-{}.img", std::process::id()));
        let _scratch = Scratch::new(&path);
        vfs_disk::create_version(&path, Format::Raw, Version::V2(8 << 20))?;
        let mut cmd = crate::qemu_with_cpus(disk, 256, "none", cpus)?;
        storage::attach_vfs(&mut cmd, &path)?;
        let mut guest = Guest::start_configured(cmd, disk, &format!("bench-{cpus}"), false)?;
        guest.deadline = Instant::now() + Duration::from_secs(300);
        guest.prompt(1)?;
        let trace = guest.command(b"run io\r", 1)?;
        if !trace.contains("Disk I/O completed.") || trace.contains("FAILED") {
            return Err(format!("benchmark failed, see {}", guest.log.display()).into());
        }
        guest.send(b"halt\r")?;
        guest.exit(59)?;
        let mut stats = std::collections::BTreeMap::new();
        let mut metrics = Vec::new();
        let mut rows = std::collections::BTreeSet::new();
        for line in trace.lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            match fields.as_slice() {
                ["METRIC", name, n, a, b, c, d] => {
                    metrics.push((*name, [*n, *a, *b, *c, *d]));
                }
                ["DOMAIN", slot, n, wait, select, throttles, periods, deficit] => {
                    let slot = slot.parse::<u64>()?;
                    let [n, wait, select, throttles, periods, deficit] =
                        [n, wait, select, throttles, periods, deficit]
                            .map(|v| v.parse::<u64>())
                            .into_iter()
                            .collect::<std::result::Result<Vec<_>, _>>()?
                            .try_into()
                            .map_err(|_| "domain fields")?;
                    if (n == 0 && (wait != 0 || select != 0))
                        || (periods == 0 && deficit != 0)
                        || stats
                            .insert(slot, [n, wait, select, throttles, periods, deficit])
                            .is_some()
                    {
                        return Err("invalid domain sample".into());
                    }
                }
                [
                    "SAMPLE",
                    load,
                    trial,
                    on,
                    elapsed,
                    cpu,
                    io,
                    n,
                    a,
                    b,
                    c,
                    tail,
                    d,
                ] => {
                    if (*on == "0") != stats.is_empty()
                        || !(c.parse::<u64>()?..=d.parse::<u64>()?).contains(&tail.parse::<u64>()?)
                    {
                        return Err("invalid domain coverage or IPC tail".into());
                    }
                    for (slot, [count, wait, select, throttles, periods, deficit]) in &stats {
                        writeln!(
                            domains,
                            "{cpus},{load},{trial},{slot},{count},{wait},{select},{throttles},{periods},{deficit}"
                        )?;
                    }
                    stats.clear();
                    if !matches!(*load, "idle" | "cpu" | "storage")
                        || !matches!(*trial, "0" | "1" | "2")
                        || !matches!(*on, "0" | "1")
                        || !rows.insert((*load, *trial, *on))
                        || *n != "1024"
                        || (*on == "0") != metrics.is_empty()
                    {
                        return Err(format!("invalid sample {line}").into());
                    }
                    let elapsed = elapsed.parse::<u64>()?;
                    let cpu = cpu.parse::<u64>()?;
                    let io = io.parse::<u64>()?;
                    if elapsed == 0
                        || (*load == "storage" && io == 0)
                        || (*load == "cpu" && cpu == 0)
                    {
                        return Err(format!("missing progress {line}").into());
                    }
                    if *on == "1" {
                        for key in [
                            "wait", "hold", "select", "admit", "storage", "poll", "orphan",
                        ] {
                            if (*load == "storage" || matches!(key, "wait" | "hold" | "select"))
                                && !metrics.iter().any(|(metric, _)| *metric == key)
                            {
                                return Err(format!("missing {key}: {line}").into());
                            }
                        }
                    }
                    metrics.push(("ipc", [*n, *a, *b, *c, *d]));
                    for (name, values) in metrics.drain(..) {
                        let numbers = values
                            .map(str::parse::<u64>)
                            .into_iter()
                            .collect::<std::result::Result<Vec<_>, _>>()?;
                        if numbers[0] == 0 || !numbers[1..].is_sorted() {
                            return Err("invalid distribution".into());
                        }
                        let p999 = if name == "ipc" { *tail } else { "" };
                        writeln!(
                            csv,
                            "{cpus},{load},{trial},{on},{elapsed},{cpu},{io},{name},{},{p999}",
                            values.join(",")
                        )?;
                    }
                }
                ["DOMAIN" | "METRIC" | "SAMPLE", ..] => {
                    return Err("malformed benchmark row".into());
                }
                _ => {}
            }
        }
        if rows.len() != 18 || !metrics.is_empty() || !stats.is_empty() {
            return Err("incomplete benchmark".into());
        }
        println!("Benchmark: {cpus} vCPUs, {} windows.", rows.len());
    }
    std::fs::write(disk.with_extension("domains.csv"), domains)?;
    std::fs::write(disk.with_extension("csv"), csv)?;
    Ok(())
}

pub fn progress(disk: &Path) -> Result<()> {
    let path = disk.with_extension(format!("timeout-{}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    vfs_disk::create_version(&path, Format::Raw, Version::V2(8 << 20))?;
    for phase in ["drain", "recover"] {
        let mut cmd = crate::qemu_with_cpus(disk, 256, "none", 4)?;
        storage::attach_vfs(&mut cmd, &path)?;
        let mut guest = Guest::start_configured(cmd, disk, phase, false)?;
        guest.deadline = Instant::now() + Duration::from_secs(120);
        guest.prompt(1)?;
        let trace = guest.command(b"run io\r", 1)?;
        if !trace.contains("Disk I/O completed.")
            || !trace.contains(&format!("Progress {phase} "))
            || trace.contains("FAILED")
        {
            return Err(format!("progress failed: {}", guest.log.display()).into());
        }
        guest.send(b"halt\r")?;
        guest.exit(59)?;
        let mut disk = vfs_disk::open(&path)?;
        let nova_abi::storage::data_volume::DataVolume::V2(v) = &mut disk else {
            return Err("expected v2".into());
        };
        let q = v.quota(481).map_err(|e| format!("{e:?}"))?;
        if q.used != if phase == "drain" { 32 } else { 0 } {
            return Err(format!("unexpected quota {q:?}").into());
        }
        if phase == "recover" {
            v.check(|_, _| {}).map_err(|e| format!("{e:?}"))?;
        }
    }
    Ok(())
}
