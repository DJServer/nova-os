//! Exercise manager persistence through the serial console on a fresh V2 disk.
use super::*;
const COUNT: usize = 64;
const LONG: &str = "frames=32:512 cpu=1000:100000 blocks=8:64 io=0:18446744073709551615 sectors=0:18446744073709551615 weight=1000 records=16";

fn verify_running(list: &str, usage_report: &str, log: &Path) -> Result<u64> {
    for i in 0..COUNT {
        let settings = if i == 0 {
            format!("subdomain=1 {LONG}")
        } else {
            "frames=16:256 blocks=8:32 records=8".to_owned()
        };
        expect(
            list,
            &format!(
                "Tenant t{i:02} package=workload owner={} {settings} running task ",
                WEB + i as u64
            ),
            log,
        )?;
        let u = usage(usage_report, &format!("t{i:02}"))?;
        if u.tasks != 1 || u.frames == 0 || u.records == 0 || u.cpu_us == 0 {
            return Err(format!("inactive tenant {i}: {u:?}").into());
        }
    }
    expect(list, "Subtree t00 domains=2", log)?;
    Ok(usage(usage_report, "t00")?.cpu_us)
}

fn verify_disk(backing: &Path, live: bool) -> Result<()> {
    let config = configuration(backing)?;
    let mut volume = vfs_disk::open(backing)?;
    let nova_abi::storage::data_volume::DataVolume::V2(v) = &mut volume else {
        return Err("expected V2".into());
    };
    v.check(|_, _| {})
        .map_err(|e| format!("volume check {e:?}"))?;
    for i in 0..COUNT {
        let name = format!("t{i:02}");
        let owner = WEB + i as u64;
        let quota = v.quota(owner).map_err(|e| format!("{e:?}"))?;
        let dir = v.lookup(["tenants", &name]);
        if live {
            if dir.map_err(|e| format!("{e:?}"))?.owner != owner
                || quota.guarantee != 8
                || !config.contains(&format!("tenant {name} package=workload owner={owner} "))
            {
                return Err(format!("missing owner {owner}").into());
            }
        } else if !matches!(dir, Err(nova_abi::storage::v2::Error::NotFound))
            || quota != Default::default()
        {
            return Err(format!("unreclaimed owner {owner}").into());
        }
    }
    if live {
        if !config.contains(LONG) || config.len() <= 4096 {
            return Err("long configuration missing".into());
        }
    } else if v.reserved_blocks() != 0
        || config
            .lines()
            .any(|l| l.starts_with("tenant ") || l.starts_with("cleanup "))
    {
        return Err("stale manager state".into());
    }
    println!(
        "Manager scale: live={live} config={} reserved={}",
        config.len(),
        v.reserved_blocks()
    );
    Ok(())
}

pub fn test(disk: &Path) -> Result<()> {
    run(disk, false)
}
pub(super) fn run(disk: &Path, server: bool) -> Result<()> {
    let backing = disk.with_extension(format!("scale-{}.img", std::process::id()));
    let package = backing.with_extension("npkg");
    let _disk = Scratch::new(&backing);
    let _package = Scratch::new(&package);
    vfs_disk::create_version(&backing, Format::Raw, Version::V2(16 << 20))?;
    crate::package::build(
        &crate::artifact("nova-workload", None),
        &package,
        PACKAGE,
        "1.0.0".parse()?,
        &[],
    )?;
    vfs_disk::install_package(&backing, SOURCE, &std::fs::read(&package)?)?;
    for pass in 1..=2 {
        let case = format!("manager-scale-{pass}");
        let mut guest = if server {
            let mut command = crate::qemu(disk, 128)?;
            crate::storage::attach_vfs(&mut command, &backing)?;
            let mut guest = Guest::launch(command, disk, &case, false, true)?;
            guest.prompt(1)?;
            guest
        } else {
            boot(disk, &backing, &case)?
        };
        guest.deadline = Instant::now() + Duration::from_secs(1200);
        let log = guest.log.clone();
        let mut n = 0;
        let report = start(&mut guest, &mut n)?;
        if pass == 1 {
            for i in 0..COUNT {
                let settings = if i == 0 {
                    format!("subdomain=1 {LONG}")
                } else {
                    "frames=16:256 blocks=8:32 records=8".to_owned()
                };
                let out = manager(
                    &mut guest,
                    &format!("create t{i:02} workload {settings}"),
                    &mut n,
                )?;
                expect(&out, &format!("Tenant t{i:02} created and saved."), &log)?;
            }
            expect(
                &manager(&mut guest, "create overflow workload", &mut n)?,
                "Refused: the manager holds its most tenants.",
                &log,
            )?;
        } else {
            expect(&report, "Manager: 64 of 64 tenants started", &log)?;
        }
        wait_for(&mut guest, &format!("Workload t63: start {pass}."), 1)?;
        let list = manager(&mut guest, "list", &mut n)?;
        let before = verify_running(&list, &manager(&mut guest, "usage", &mut n)?, &log)?;
        if pass == 2 {
            for i in (0..COUNT).rev() {
                if i == 0 {
                    let report = manager(&mut guest, "usage", &mut n)?;
                    let victim = usage(&report, "t00")?;
                    if victim.tasks != 1 || victim.cpu_us <= before {
                        return Err("victim stalled".into());
                    }
                }
                let out = manager(&mut guest, &format!("destroy t{i:02}"), &mut n)?;
                expect(
                    &out,
                    &format!("Tenant t{i:02} destroyed: 1 tasks cancelled"),
                    &log,
                )?;
            }
        }
        stop_mode(&mut guest, &mut n, server)?;
        verify_disk(&backing, pass == 1)?;
    }
    Ok(())
}
