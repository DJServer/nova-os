use std::{
    fs,
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

use nova_abi::{
    ipc::{RECEIVE, RECEIVE_WAIT},
    scrollback::MAX_VISIBLE_ROWS,
    storage::{
        CATALOG_SECTORS, LEGACY_DISK_BYTES, SECTOR_BYTES, Sector,
        binary::MAX_BINARY_BYTES,
        cache::Stats,
        files::{LEGACY_DIRECTORY_SECTORS, MAX_FILE_WRITE_CHUNK, MAX_SAVED_FILE_TEXT},
        installed::REGISTRY_SECTORS,
    },
    user::{CHILD_IPC_BASE, CHILD_IPC_STRIDE, EXTENDED_TEXT_BASE, HELLO_EXIT_MARKER, TEXT_BASE},
};

use crate::{
    Result, expect_ordered_lines, qemu, release, serial_value, storage, verify_reclaimed,
    verify_reclaimed_frames, verify_task_launch, verify_task_launch_at,
};

mod benchmark;
pub use benchmark::{benchmark, progress};
mod cpu;
mod desktop;
mod disk;
mod domains;
mod io;
mod manager;
mod namespaces;
mod tenants;

pub use cpu::{test as test_cpu_isolation, test_cpu_demand, test_cpu_topologies};
mod periods;
pub use periods::test_delivery;
pub fn test_periods(disk: &Path) -> Result<()> {
    io::run(disk, true, false)?;
    cpu::run(disk, true)
}
pub use desktop::{
    test as test_desktop, test_apps as test_desktop_apps, test_boot as test_desktop_boot,
    test_files, test_recovery as test_desktop_recovery, test_sdk as test_desktop_sdk,
    test_settings,
};
pub use disk::test as test_disk_quotas;
pub use domains::{test as test_domains, test_wakes};
pub use io::{reopen as test_disk_reopen, test as test_disk_io};
pub fn test_disk_wall(disk: &Path) -> Result<()> {
    io::run(disk, true, true)
}
pub use manager::test as test_manager;
pub use manager::{test_scale as test_manager_scale, test_server};
pub use namespaces::test as test_namespaces;
pub use tenants::{
    profile_case, profile_lock, test as test_tenants, test_fixed_work, test_fixed_work_image,
    test_home_wake, test_task_scale, test_wait_queue,
};

const PROMPT: &str = "nova> ";
const SHELL_PROMPT: &str = "nova$ ";

pub fn test_cpu_topology(disk: &Path, no_rsdp: &Path, tlb_timeout: &Path) -> Result<()> {
    for count in [1, 4, 8] {
        let command = crate::qemu_with_cpus(disk, 128, "none", count)?;
        let case = format!("cpu-topology-{count}");
        let mut guest = Guest::start_configured(command, disk, &case, false)?;
        let summary =
            format!("CPU topology: BSP APIC 0, {count} enabled, LAPIC address 0xfee00000.");
        let processors = (0..count).map(|id| {
            let role = if id == 0 { "bootstrap" } else { "secondary" };
            format!("CPU APIC {id}, ACPI UID {id}, {role}.")
        });
        let expected: Vec<_> = std::iter::once(summary).chain(processors).collect();
        let lines: Vec<_> = expected.iter().map(String::as_str).collect();
        let boot = guest.prompt(1)?;
        expect_ordered_lines(&boot, &lines)
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        verify_parked_aps(&boot, count)
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        expect_ordered_lines(&boot, &["NUMA topology: not described (no SRAT)."])
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        if count > 1 {
            expect_ordered_lines(&boot, &["AP interrupts: xAPIC mode."])
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_ap_interrupts(&boot, count - 1)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_shared_tlb(&boot, count - 1)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_task_residency(&boot)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_user_dispatch(&boot, count)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_run_queue(&boot, count)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_system_calls(&boot, count)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
            verify_ipc(&boot, count)
                .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        } else if boot.lines().any(|line| {
            line.starts_with("AP interrupts:")
                || line.starts_with("Shared TLB:")
                || is_task_probe_line(line)
        }) {
            return Err("single-CPU boot unexpectedly ran AP interrupt probes".into());
        }
        let result = guest.command(b"cpus\r", 1)?;
        expect_ordered_lines(&result, &lines)
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        if result
            .lines()
            .filter(|line| line.starts_with("CPU APIC "))
            .count()
            != count as usize
        {
            return Err(format!("unexpected CPU records. See {}", guest.log.display()).into());
        }
        verify_cpu_demo(&mut guest, &boot, 2)?;
        let root = release::bootstrap_root(&boot)?;
        verify_buffers(&guest.command(b"run buffers\r", 3)?, root)
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
        guest.send(b"halt\r")?;
        guest.exit(59)?;
    }

    let command = crate::qemu_with_cpus(no_rsdp, 128, "none", 4)?;
    let mut guest = Guest::start_configured(command, no_rsdp, "cpu-topology", false)?;
    let boot = guest.prompt(1)?;
    expect_ordered_lines(
        &boot,
        &[
            "CPU topology: unavailable (missing ACPI root or local APIC).",
            "AP startup: skipped (ACPI inventory or loader handoff unavailable).",
        ],
    )
    .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
    if boot.lines().any(|line| {
        line.starts_with("Shared TLB:")
            || is_task_probe_line(line)
            || (line.starts_with("AP ")
                && (line.contains(": parked root=") || line.contains("wake-ipis=")))
    }) {
        return Err("a missing ACPI handoff still released an AP".into());
    }
    let result = guest.command(b"cpus\r", 1)?;
    expect_ordered_lines(&result, &["CPU topology: unavailable."])?;
    verify_cpu_demo(&mut guest, &boot, 2)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    let command = crate::qemu_with_cpus(tlb_timeout, 128, "none", 4)?;
    let mut guest = Guest::start_configured(command, tlb_timeout, "cpu-topology", false)?;
    let boot = guest.prompt(1)?;
    verify_ap_interrupts(&boot, 3)?;
    expect_ordered_lines(
        &boot,
        &["Shared TLB: kept 2 frames reserved (AP acknowledgement timed out)."],
    )
    .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
    if boot
        .lines()
        .any(|line| line.starts_with("Shared TLB:") && line.contains("frames recycled"))
    {
        return Err("an incomplete shootdown recycled the probe frames".into());
    }
    if boot.lines().any(is_task_probe_line) {
        return Err("task residency probe ran after an incomplete shootdown".into());
    }
    verify_cpu_demo(&mut guest, &boot, 1)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn is_task_probe_line(line: &str) -> bool {
    line.starts_with("Task residency:")
        || line.starts_with("Task ownership:")
        || line.starts_with("AP user dispatch:")
        || line.starts_with("Run queue:")
        || line.starts_with("AP system calls:")
        || line.starts_with("AP IPC:")
        || line.starts_with("AP task ")
}

/// One task per CPU slot runs at least four slices; which AP runs a slice varies.
/// The run-queue and system-call probes start one task per CPU, up to the
/// AP task table's eight.
fn probe_tasks(cpus: u32) -> u32 {
    cpus.min(8)
}

fn verify_run_queue(boot: &str, cpus: u32) -> Result<()> {
    let tasks = probe_tasks(cpus);
    let summary = serial_value(boot, &format!("Run queue: {tasks} tasks finished "))?;
    let (slices, summary) = summary
        .split_once(" slices on ")
        .ok_or("missing the queued task slices")?;
    if slices.parse::<u32>()? < 4 * tasks {
        return Err(format!("queued tasks ran only {slices} slices").into());
    }
    let (used, summary) = summary
        .split_once(" APs with ")
        .ok_or("missing the APs that ran queued tasks")?;
    let (steals, summary) = summary
        .split_once(" steals and ")
        .ok_or("missing the queued task steals")?;
    let (migrations, frames) = summary
        .split_once(" migrations; ")
        .ok_or("missing the queued task migrations")?;
    let (used, steals) = (used.parse::<u32>()?, steals.parse::<u32>()?);
    let migrations = migrations.parse::<u32>()?;
    // The batch starts on the first AP's queue, so other APs must steal.
    let valid = if cpus == 2 {
        used == 1 && steals == 0 && migrations == 0
    } else {
        (2..cpus).contains(&used) && steals > 0
    };
    if !valid {
        return Err(
            format!("queued tasks did not spread over APs: {used} APs, {steals} steals").into(),
        );
    }
    if frames != format!("{} frames reclaimed.", 6 * tasks) {
        return Err(format!("unexpected queued task reclamation: {frames:?}").into());
    }
    Ok(())
}

/// One task per CPU slot yields three times, writes one console line byte by
/// byte, writes an invalid byte and is denied a spawn. Each task's line comes
/// out whole, though lines of different tasks may come in any order.
fn verify_system_calls(boot: &str, cpus: u32) -> Result<()> {
    let tasks = probe_tasks(cpus);
    for id in 1..=tasks {
        let line = format!("AP task {id} console: hello {id}");
        let found = boot.lines().filter(|candidate| *candidate == line).count();
        if found != 1 {
            return Err(format!("expected one console line {line:?}, found {found}").into());
        }
    }
    if boot
        .lines()
        .filter(|line| line.starts_with("AP task "))
        .count()
        != tasks as usize
    {
        return Err("unexpected AP task console lines".into());
    }
    let summary = serial_value(boot, &format!("AP system calls: {tasks} tasks on "))?;
    let expected = format!(
        " APs; the APs served {} yields and denied {tasks} spawns; the BSP served {} console writes and rejected {tasks}; ",
        3 * tasks,
        9 * tasks,
    );
    let (used, rest) = summary
        .split_once(&expected)
        .ok_or_else(|| format!("unexpected AP system call summary: {summary:?}"))?;
    let used = used.parse::<u32>()?;
    let (interrupted, frames) = rest
        .split_once(" slices interrupted; ")
        .ok_or("missing interrupted system-call slices")?;
    interrupted.parse::<u32>()?;
    if frames != format!("{} frames reclaimed.", 6 * tasks) {
        return Err(format!("unexpected system-call task reclamation: {frames:?}").into());
    }
    if !(1..cpus).contains(&used) {
        return Err(format!("system-call tasks ran on {used} APs").into());
    }
    Ok(())
}

/// The probe tasks form client and echo pairs that exchange sixteen rounds
/// over one channel each; every task sends once per round. Every parked
/// receive is woken once, and each echo task sees its client's exit.
fn verify_ipc(boot: &str, cpus: u32) -> Result<()> {
    let tasks = probe_tasks(cpus) & !1;
    let pairs = tasks / 2;
    let summary = serial_value(
        boot,
        &format!(
            "AP IPC: {pairs} pairs exchanged {} messages on ",
            16 * tasks
        ),
    )?;
    let (used, rest) = summary
        .split_once(" APs; ")
        .ok_or_else(|| format!("unexpected AP IPC summary: {summary:?}"))?;
    let (parks, rest) = rest
        .split_once(" receives parked and ")
        .ok_or("missing the parked IPC receives")?;
    let (wakes, rest) = rest
        .split_once(" woken, ")
        .ok_or("missing the woken IPC receives")?;
    let (remote, rest) = rest
        .split_once(" on another CPU; ")
        .ok_or("missing the remote IPC wakeups")?;
    let expected = format!(
        "{pairs} receivers saw the sender's exit; {} frames reclaimed.",
        6 * tasks
    );
    if rest != expected {
        return Err(format!("unexpected AP IPC ending: {rest:?}").into());
    }
    let (used, parks, wakes, remote) = (
        used.parse::<u32>()?,
        parks.parse::<u32>()?,
        wakes.parse::<u32>()?,
        remote.parse::<u32>()?,
    );
    if !(1..cpus).contains(&used) || parks == 0 || wakes != parks || remote > wakes {
        return Err(format!("unexpected AP IPC scheduling: {summary:?}").into());
    }
    Ok(())
}

fn verify_user_dispatch(boot: &str, cpus: u32) -> Result<()> {
    let peer = if cpus == 2 { 1 } else { 2 };
    expect_ordered_lines(
        boot,
        &[&format!(
            "AP user dispatch: AP 1 returned a system call, AP {peer} preempted the task by timer, AP 1 resumed it to exit."
        )],
    )?;
    let frames = serial_value(
        boot,
        "AP user dispatch: user #PF at 0xffffffff80000000 isolated on AP 1; ",
    )?
    .strip_suffix(" frames reclaimed.")
    .ok_or("missing reclamation evidence after the user fault")?
    .parse::<usize>()?;
    if frames == 0 {
        return Err("the AP user task must own frames to reclaim".into());
    }
    Ok(())
}

fn verify_task_residency(boot: &str) -> Result<()> {
    expect_ordered_lines(
        boot,
        &["Task ownership: BSP and AP 1 excluded each other; BSP -> AP -> BSP verified."],
    )?;
    let evidence = serial_value(boot, "Task residency: AP 1 held root ")?;
    let (root, evidence) = evidence
        .split_once(", retirement blocked, ")
        .ok_or("expected retirement to refuse the active root")?;
    let frames = evidence
        .strip_suffix(" frames reclaimed after departure.")
        .ok_or("missing reclamation evidence after AP departure")?
        .parse::<usize>()?;
    if crate::hex(root)? == release::bootstrap_root(boot)? || frames == 0 {
        return Err("the AP must use a disposable task root with owned frames".into());
    }
    Ok(())
}

fn verify_shared_tlb(boot: &str, ap_count: u32) -> Result<()> {
    let series = (1..=ap_count).map(|id| {
        format!(
            "AP {id}: shared before=0x1122334455667788 after=0x8877665544332211 invalidations=2."
        )
    });
    let summary =
        format!("Shared TLB: {ap_count} APs acknowledged both invalidations, 2 frames recycled.");
    let expected: Vec<_> = series.chain(std::iter::once(summary)).collect();
    let lines: Vec<_> = expected.iter().map(String::as_str).collect();
    expect_ordered_lines(boot, &lines)
}

fn verify_ap_interrupts(boot: &str, ap_count: u32) -> Result<()> {
    let series = (1..=ap_count).map(|apic| format!("AP {apic}: wake-ipis=2 one-shot-ticks=2."));
    let summary = format!("AP interrupts: {ap_count}/{ap_count} completed 2 rounds.");
    let expected: Vec<_> = series.chain(std::iter::once(summary)).collect();
    let lines: Vec<_> = expected.iter().map(String::as_str).collect();
    expect_ordered_lines(boot, &lines)
}

/// The machine of ADR 0098's ceiling on QEMU: 256 logical CPUs, whose APIC
/// IDs reach 255 and need x2APIC, in two NUMA nodes with SLIT distances.
/// A second boot runs 16 x2APIC CPUs without an SRAT.
pub fn test_cpu_scale(disk: &Path) -> Result<()> {
    cpu_inventory(disk, &[256, 16])
}

pub fn test_cpu_inventory(disk: &Path) -> Result<()> {
    if crate::local_smp() {
        return cpu_inventory(disk, &[2, 3, 6, 8]);
    }
    cpu_inventory(disk, &[2, 3, 6, 8, 12, 24, 32, 64])
}

fn cpu_inventory(disk: &Path, counts: &[u32]) -> Result<()> {
    const NODE_BYTES: u64 = 128 << 20;
    // QEMU leaves the legacy hole from 640 KiB to 1 MiB out of node 0.
    const LEGACY_HOLE: u64 = 384 << 10;
    for &count in counts {
        let numa = count == 256;
        let ram = if count >= 64 { 256 } else { 128 };
        let mut command = crate::qemu_with_cpus(disk, ram, "none", count)?;
        command.args(["-cpu", "qemu64,x2apic=on"]);
        if numa {
            let half = count / 2;
            command.args([
                "-object",
                "memory-backend-ram,id=node0,size=128M",
                "-object",
                "memory-backend-ram,id=node1,size=128M",
                "-numa",
                &format!("node,nodeid=0,cpus=0-{},memdev=node0", half - 1),
                "-numa",
                &format!("node,nodeid=1,cpus={half}-{},memdev=node1", count - 1),
                "-numa",
                "dist,src=0,dst=1,val=21",
            ]);
        }
        let case = format!("cpu-scale-{count}");
        let mut guest = Guest::start_configured(command, disk, &case, false)?;
        let started = Instant::now();
        let boot = guest.prompt(1)?;
        let elapsed = started.elapsed();
        let summary =
            format!("CPU topology: BSP APIC 0, {count} enabled, LAPIC address 0xfee00000.");
        let processors = (0..count).map(|id| {
            let role = if id == 0 { "bootstrap" } else { "secondary" };
            format!("CPU APIC {id}, ACPI UID {id}, {role}.")
        });
        let topology = if numa {
            vec![
                "NUMA topology: 2 nodes, 3 memory ranges, SLIT distances.".to_string(),
                format!(
                    "NUMA node 0: proximity 0, {} CPUs, {} bytes, distances 10 21.",
                    count / 2,
                    NODE_BYTES - LEGACY_HOLE
                ),
                format!(
                    "NUMA node 1: proximity 1, {} CPUs, {NODE_BYTES} bytes, distances 21 10.",
                    count / 2
                ),
            ]
        } else {
            vec!["NUMA topology: not described (no SRAT).".to_string()]
        };
        let expected: Vec<_> = std::iter::once(summary)
            .chain(processors)
            .chain(topology)
            .collect();
        let lines: Vec<_> = expected.iter().map(String::as_str).collect();
        let log = guest.log.clone();
        let check =
            |result: Result<()>| result.map_err(|error| format!("{error}. See {}", log.display()));
        check(expect_ordered_lines(&boot, &lines))?;
        check(verify_parked_aps(&boot, count))?;
        check(expect_ordered_lines(
            &boot,
            &["AP interrupts: x2APIC mode."],
        ))?;
        check(verify_ap_interrupts(&boot, count - 1))?;
        check(verify_shared_tlb(&boot, count - 1))?;
        check(verify_task_residency(&boot))?;
        check(verify_user_dispatch(&boot, count))?;
        check(verify_run_queue(&boot, count))?;
        check(verify_system_calls(&boot, count))?;
        check(verify_ipc(&boot, count))?;
        let result = guest.command(b"cpus\r", 1)?;
        check(expect_ordered_lines(&result, &lines))?;
        verify_cpu_demo(&mut guest, &boot, 2)?;
        guest.send(b"halt\r")?;
        guest.exit(59)?;
        println!(
            "CPU scale: {count} CPUs reached the prompt in {:.1} s.",
            elapsed.as_secs_f64()
        );
    }
    Ok(())
}

fn verify_parked_aps(boot: &str, count: u32) -> Result<()> {
    let root = release::bootstrap_root(boot)?;
    let mut stack_pages = std::collections::BTreeSet::new();
    for apic in 1..count {
        let observation = serial_value(boot, &format!("AP {apic}: parked root="))?;
        let (ap_root, observation) = observation.split_once(" rsp=").ok_or("missing AP stack")?;
        let (rsp, guards) = observation
            .split_once(" guard-ist=")
            .ok_or("missing AP guard probes")?;
        let (first, second) = guards
            .trim_end_matches('.')
            .split_once('/')
            .ok_or("missing AP guard result")?;
        let (rsp, ist) = (crate::hex(rsp)?, crate::hex(first)?);
        if crate::hex(ap_root)? != root
            || ist == 0
            || ist != crate::hex(second)?
            || !stack_pages.insert(rsp / nova_abi::FRAME_SIZE)
            || !stack_pages.insert(ist / nova_abi::FRAME_SIZE)
        {
            return Err(
                format!("AP {apic} did not use its own stack and IST on the private root").into(),
            );
        }
    }
    let expected = format!("AP startup: {0}/{0} parked.", count - 1);
    if !boot.lines().any(|line| line == expected) {
        return Err(format!("missing AP startup result {expected:?}").into());
    }
    Ok(())
}

fn verify_cpu_demo(guest: &mut Guest, boot: &str, prompts: usize) -> Result<()> {
    let demo = guest.command(b"run\r", prompts)?;
    release::verify_demo(&demo, release::bootstrap_root(boot)?)?;
    if !demo.lines().any(|line| line == "Task demo completed.") {
        return Err(format!("task demo failed. See {}", guest.log.display()).into());
    }
    let observed = demo.lines().any(|line| line.starts_with("Runtime lock: "));
    if boot.contains("AP IPC: ") {
        verify_runtime_lock(&demo, 4)
            .map_err(|error| format!("{error}. See {}", guest.log.display()))?;
    } else if observed {
        return Err("a guest without AP probes observed the runtime".into());
    }
    Ok(())
}

/// Label a four-CPU guest's error with its serial log.
pub(crate) fn four_cpus<T>(result: Result<T>, log: &Path) -> Result<T> {
    result.map_err(|error| format!("four CPUs: {error}. See {}", log.display()).into())
}

/// Idle APs ran slices of the program's ordinary tasks. Every slice ended at
/// a system call or fault that restarts on the BSP, or at a preemption, and
/// the APs returned or the BSP took back every lent task. Returns the slices
/// and the preempted ones.
/// The AP loan report of ADRs 0112, 0113 and 0114.
pub(crate) struct Loans {
    pub slices: u64,
    pub served: u64,
    pub yielded: u64,
    pub waited: u64,
    pub calls: u64,
    pub preempted: u64,
    pub recalled: u64,
    pub idled: u64,
    pub wakes: u64,
    pub idle_ticks: u64,
    pub heaps: u64,
    pub faults: u64,
    pub objects: u64,
    pub exited: u64,
}

// A spurious vector can also end HLT. More than one interrupt
// may arrive before interrupts are masked again.
fn wakes_cover_halts(halts: u64, ap: u64, pit: u64, spurious: u64) -> bool {
    halts <= ap.saturating_add(pit).saturating_add(spurious)
}

#[test]
fn scheduler_halts_require_an_observed_interrupt() {
    assert!(wakes_cover_halts(0, 0, 0, 0));
    assert!(wakes_cover_halts(3, 2, 1, 0));
    assert!(wakes_cover_halts(1, 0, 1, 0));
    assert!(!wakes_cover_halts(1, 0, 0, 0));
    assert!(!wakes_cover_halts(4, 2, 1, 0));
    assert!(wakes_cover_halts(4, 2, 1, 1));
    assert!(!wakes_cover_halts(5, 2, 1, 1));
}

pub(crate) fn verify_loans(trace: &str) -> Result<Loans> {
    let summary = serial_value(trace, "AP loans: ")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let number = |index: usize| numbers.get(index).copied().unwrap_or(0);
    let expected = format!(
        "{} slices of ordinary tasks ran on {} APs; the APs served {} system calls, {} of them heap changes and {} object calls, {} slices ended at a served yield, {} at a served mailbox wait and {} at a served exit; {} system calls and {} faults restart on the BSP, {} of the calls given back for a recall; {} slices were preempted; the BSP recalled {} running and cancelled {} offered, and idled {} times beside lent tasks, woken {} times by APs and {} times by the PIT, with {} spurious PIC and {} spurious APIC interrupts.",
        number(0),
        number(1),
        number(2),
        number(3),
        number(4),
        number(5),
        number(6),
        number(7),
        number(8),
        number(9),
        number(10),
        number(11),
        number(12),
        number(13),
        number(14),
        number(15),
        number(16),
        number(17),
        number(18),
    );
    let [
        slices,
        cpus,
        served,
        heaps,
        objects,
        yielded,
        waited,
        exited,
        calls,
        faults,
        deferred,
        preempted,
        recalled,
        _,
        idled,
        wakes,
        idle_ticks,
        pic,
        apic,
    ] = numbers[..]
    else {
        return Err(format!("unexpected AP loan summary: {summary:?}").into());
    };
    let unconfirmed = serial_value(trace, "BSP unconfirmed halts: ")?.parse::<u64>()?;
    let late = serial_value(trace, "BSP late interrupts: ")?.parse::<u64>()?;
    let after_ready = serial_value(trace, "BSP interrupts after ready: ")?.parse::<u64>()?;
    if after_ready > late || late > unconfirmed || unconfirmed > idled {
        return Err(format!(
            "invalid idle counters {after_ready} after ready, {late} late, {unconfirmed} unconfirmed, {idled} halts"
        ).into());
    }
    // Every slice ends once: at a served yield, mailbox wait or exit, an
    // unserved call, a fault or an interrupt.
    if summary != expected
        || slices == 0
        || cpus == 0
        || yielded + waited + exited + heaps + objects > served
        || !wakes_cover_halts(idled, wakes, idle_ticks, pic.saturating_add(apic))
        || deferred > calls
        || yielded + waited + exited + calls + faults + preempted != slices
    {
        return Err(format!("unexpected AP loan summary: {summary:?}").into());
    }
    Ok(Loans {
        slices,
        served,
        yielded,
        waited,
        calls,
        preempted,
        recalled,
        idled,
        wakes,
        idle_ticks,
        heaps,
        faults,
        objects,
        exited,
    })
}

/// The object page report of ADR 0119: the pages APs unmapped and the
/// BSP's flushes of stale translations. Returns both.
pub(crate) fn verify_object_pages(trace: &str) -> Result<(u64, u64)> {
    let summary = serial_value(trace, "Object pages: ")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [unmaps, flushes] = numbers[..] else {
        return Err(format!("unexpected object page summary: {summary:?}").into());
    };
    // Each flush follows at least one unmap on an AP.
    if summary
        != format!(
            "APs unmapped {unmaps} object pages, and the BSP flushed stale translations {flushes} times before touching object pages."
        )
        || flushes > unmaps
    {
        return Err(format!("unexpected object page summary: {summary:?}").into());
    }
    Ok((unmaps, flushes))
}

/// The CPU time report of ADR 0121, in microseconds.
pub(crate) struct CpuTime {
    pub aps: u64,
    pub retired: u64,
}

/// The program's last CPU time line is whole and consistent: no CPU was
/// charged more than the elapsed time, the CPUs charged what the retired
/// tasks held, their domains hold the same, and a fresh 10 ms PIT window
/// measured with the calibrated TSC frequency lasts 9 to 11 ms.
pub(crate) fn verify_cpu_time(trace: &str) -> Result<CpuTime> {
    const PREFIX: &str = "CPU time: tasks were charged ";
    let summary = trace
        .lines()
        .rev()
        .find_map(|line| line.trim_end().strip_prefix(PREFIX))
        .ok_or("missing the CPU time report")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [
        bsp,
        aps,
        cpus,
        busiest,
        elapsed,
        retired,
        domains,
        10,
        window,
    ] = numbers[..]
    else {
        return Err(format!("unexpected CPU time summary: {summary:?}").into());
    };
    if summary
        != format!(
            "{bsp} us on the BSP and {aps} us on {cpus} APs, at most {busiest} us on one, of {elapsed} us elapsed; retired tasks held {retired} us and their domains {domains} us; a 10 ms PIT window measured {window} us."
        )
        || retired == 0
        || bsp > elapsed
        || busiest > elapsed
        || aps > cpus * busiest
        // Each figure is rounded down to a microsecond on its own.
        || retired.abs_diff(bsp + aps) > 1
        || domains != retired
        || !(9_000..=11_000).contains(&window)
    {
        return Err(format!("unexpected CPU time summary: {summary:?}").into());
    }
    Ok(CpuTime { aps, retired })
}

/// The task placement report of ADR 0118.
pub(crate) struct Placement {
    pub placed: u64,
    pub own: u64,
    pub stolen: u64,
}

/// The placement line is whole, and APs and the BSP took from AP run queues
/// no more tasks than were queued there.
pub(crate) fn verify_placement(trace: &str) -> Result<Placement> {
    let summary = serial_value(trace, "Task placement: ")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [placed, own, stolen, handed, bsp_stolen] = numbers[..] else {
        return Err(format!("unexpected task placement summary: {summary:?}").into());
    };
    let expected = format!(
        "{placed} times an ordinary task was queued on an AP; APs took {own} slices from their own queues and stole {stolen}; the BSP handed {handed} running tasks to APs and took {bsp_stolen} from APs' queues."
    );
    let published = serial_value(trace, "AP local publications: ")?.parse::<u64>()?;
    let local = serial_value(trace, "AP local steals: ")?.parse::<u64>()?;
    if local > published
        || summary != expected
        || own + stolen + bsp_stolen > placed
        || handed > placed
    {
        return Err(format!("unexpected task placement summary: {summary:?}").into());
    }
    Ok(Placement {
        placed,
        own,
        stolen: stolen + local,
    })
}

#[test]
fn placement_accounts_for_each_queue_source_independently() {
    let trace = "Task placement: 135 times an ordinary task was queued on an AP; APs took 124 slices from their own queues and stole 10; the BSP handed 0 running tasks to APs and took 1 from APs' queues.\nAP local publications: 2\nAP local steals: 1";
    assert_eq!(verify_placement(trace).unwrap().stolen, 11);
    assert!(verify_placement(&trace.replace("stole 10", "stole 11")).is_err());
    assert!(verify_placement(&trace.replace("steals: 1", "steals: 3")).is_err());
}

/// An AP checked the runtime under the kernel lock while the program ran,
/// found every invariant held and saw at least `live` live tasks at once.
/// Returns the snapshots it checked.
pub(crate) fn verify_runtime_lock(trace: &str, live: u64) -> Result<u64> {
    // The observer's own line arrives while the BSP writes the program's
    // lines, and must come out whole and once (ADR 0111).
    let started: Vec<_> = trace
        .lines()
        .filter(|line| line.contains("observes the program"))
        .collect();
    let [started] = started[..] else {
        return Err(format!("expected one observer start line, found {started:?}").into());
    };
    let cpu = started
        .strip_prefix("Runtime lock: AP ")
        .and_then(|rest| rest.strip_suffix(" observes the program."))
        .ok_or_else(|| format!("garbled observer start line {started:?}"))?;
    cpu.parse::<u32>()
        .map_err(|_| format!("garbled observer start line {started:?}"))?;
    let summary = serial_value(trace, &format!("Runtime lock: AP {cpu} checked "))?;
    let (snapshots, rest) = summary
        .split_once(" snapshots of up to ")
        .ok_or("missing the runtime snapshots")?;
    let (seen, rest) = rest
        .split_once(" live and ")
        .ok_or("missing the live tasks the observer saw")?;
    let (_, rest) = rest
        .split_once(" runnable tasks; the kernel lock was taken ")
        .ok_or("missing the runnable tasks the observer saw")?;
    let (taken, rest) = rest
        .split_once(" times, ")
        .ok_or("missing the kernel lock acquisitions")?;
    let waits = rest
        .strip_suffix(" after waiting.")
        .ok_or("missing the kernel lock waits")?;
    let (snapshots, seen, taken, waits) = (
        snapshots.parse::<u64>()?,
        seen.parse::<u64>()?,
        taken.parse::<u64>()?,
        waits.parse::<u64>()?,
    );
    if snapshots == 0 || seen < live || taken <= snapshots || waits > taken {
        return Err(format!("unexpected runtime observation: {summary:?}").into());
    }
    verify_tickets(
        serial_value(trace, "Runtime tickets: ")?,
        snapshots,
        taken,
        waits,
    )?;
    Ok(snapshots)
}

fn verify_tickets(line: &str, snapshots: u64, total: u64, waits: u64) -> Result<()> {
    let fields: Vec<_> = line.split_whitespace().collect();
    let [
        "observer",
        ow,
        "waits",
        "in",
        oa,
        "other",
        rw,
        "waits",
        "in",
        ra,
    ] = fields.as_slice()
    else {
        return Err("malformed runtime ticket report".into());
    };
    let ow = ow.parse::<u64>()?;
    let oa = oa
        .strip_suffix(',')
        .ok_or("missing observer delimiter")?
        .parse::<u64>()?;
    let rw = rw.parse::<u64>()?;
    let ra = ra
        .strip_suffix('.')
        .ok_or("missing ticket terminator")?
        .parse::<u64>()?;
    if ow > oa
        || rw > ra
        || oa < snapshots
        || ra == 0
        || oa.checked_add(ra) != Some(total)
        || ow.checked_add(rw) != Some(waits)
    {
        return Err(format!("inconsistent runtime tickets: {line}").into());
    }
    Ok(())
}

#[test]
fn observer_tickets_reconcile_with_the_global_lock() {
    let report = "observer 2 waits in 5, other 4 waits in 8.";
    assert!(verify_tickets(report, 4, 13, 6).is_ok());
    assert!(verify_tickets(report, 6, 13, 6).is_err());
    assert!(verify_tickets(report, 4, 12, 6).is_err());
    assert!(verify_tickets(report, 4, 13, 7).is_err());
    assert!(verify_tickets("observer 6 waits in 5, other 0 waits in 8.", 4, 13, 6).is_err());
}

pub fn test(disk: &Path, faulty: &Path, invalid_hello: &Path, faulting_child: &Path) -> Result<()> {
    test_run(disk)?;
    test_fault(faulty)?;
    test_invalid_hello(invalid_hello)?;
    test_shell(disk)?;
    test_storage(disk)?;
    test_storage_migration(disk)?;
    let mut guest = Guest::start(faulting_child, "child-fault")?;
    let root = release::bootstrap_root(&guest.prompt(1)?)?;
    verify_launcher(&guest.command(b"run launcher\r", 1)?, root, 0, 0, true)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    let mut guest = Guest::start(disk, "halt")?;
    guest.prompt(1)?;
    let network = guest.command(b"net\r", 1)?;
    if !network.ends_with("Virtio net: adapter not found.\r\n") {
        return Err(format!("unexpected result without a network adapter: {network:?}").into());
    }
    let probe = guest.command(b"net probe\r", 2)?;
    if !probe.ends_with("Virtio net: adapter not found.\r\n") {
        return Err(format!("unexpected Ethernet probe without an adapter: {probe:?}").into());
    }
    let ipv4 = guest.command(b"net ipv4\r", 3)?;
    if !ipv4.ends_with("Virtio net: adapter not found.\r\n") {
        return Err(format!("unexpected IPv4 probe without an adapter: {ipv4:?}").into());
    }
    guest.send(b"halt\r")?;
    let trace = guest.exit(59)?;
    if !trace.contains("nova> halt\r\nHalting NovaOS.\r\n") || task_demo_started(&trace) {
        return Err("halt did not stop at the boot console".into());
    }
    Ok(())
}

fn test_run(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "run")?;
    let boot = guest.prompt(1)?;
    if serial_value(&boot, "Hello ELF: entry=")? != "0x400020" {
        return Err("unexpected hello ELF entry".into());
    }
    let (entries, bytes) = serial_value(&boot, "Memory map: ")?
        .split_once(" entries, ")
        .ok_or("missing boot memory count")?;
    let bytes = bytes
        .strip_suffix(" usable bytes")
        .ok_or("missing boot memory size")?;
    let memory = format!("Usable physical memory: {bytes} bytes in {entries} map entries");
    let version = format!("Version: NovaOS {} x86_64", env!("CARGO_PKG_VERSION"));
    let mut oversized = [b' '; 66];
    oversized[..3].copy_from_slice(b"run");
    oversized[65] = b'\n';
    let increment_usage = "Usage: increment <unsigned 64-bit decimal integer>";
    let commands: &[(&[u8], &str)] = &[
        (b"help\r\n", "increment <number>  Ask the increment service"),
        (b"versionz\x7f\r\n", &version),
        (b"memoz\x08ry\n", &memory),
        (b"no-such-command\n", "Unknown command."),
        (&oversized, "Command is too long."),
        (b"r\x1bun\n", "Invalid console input."),
        (b"\r\n", "\r\n"),
        (b"increment\r", increment_usage),
        (b"increment -1\r", increment_usage),
        (b"increment 18446744073709551616\r", increment_usage),
    ];
    for (index, &(input, expected)) in commands.iter().enumerate() {
        let prompts = index + 1;
        let response = guest.command(input, prompts)?;
        if !response.contains(expected) || task_demo_started(&response) {
            return Err(format!(
                "unexpected response for console command {}. See {}",
                index + 1,
                guest.log.display()
            )
            .into());
        }
    }
    let root = release::bootstrap_root(&boot)?;
    let mut prompts = commands.len() + 1;
    verify_hello(&guest.command(b"run hello\r", prompts)?, root, 0)?;
    prompts += 1;
    for reused in [6, 24] {
        let demo = guest.command(b"run\r", prompts)?;
        prompts += 1;
        verify_return(&demo, reused, "Task demo completed.")?;
        release::verify_demo(&demo, root)?;
        let response = guest.command(b"memory\n", prompts)?;
        prompts += 1;
        if !response.contains(&memory) {
            return Err("console lost the boot memory summary after run".into());
        }
    }
    verify_hello(&guest.command(b"run hello\r", prompts)?, root, 6)?;
    prompts += 1;
    for input in [41u64, u64::MAX - 1, u64::MAX] {
        let command = format!("increment {input}\r");
        let response = guest.command(command.as_bytes(), prompts)?;
        verify_increment(&response, root, input)?;
        prompts += 1;
    }
    verify_hello(&guest.command(b"run hello\r", prompts)?, root, 6)?;
    prompts += 1;
    verify_launcher(
        &guest.command(b"run launcher\r", prompts)?,
        root,
        6,
        6,
        false,
    )?;
    prompts += 1;
    verify_init(&guest.command(b"run init\r", prompts)?, root)?;
    prompts += 1;
    verify_buffers(&guest.command(b"run buffers\r", prompts)?, root)?;
    guest.send(b"halt\r")?;
    let trace = guest.exit(59)?;
    if trace.matches("Paging: private CR3 ").count() != 1
        || trace.matches("NovaOS boot console.").count() != 1
        || !trace.ends_with("Halting NovaOS.\r\n")
    {
        return Err("expected all console workloads and halt in the same boot".into());
    }
    Ok(())
}

fn verify_increment(trace: &str, kernel_root: u64, input: u64) -> Result<()> {
    let client = verify_task_launch(trace, 1)?;
    let service = verify_task_launch(trace, 2)?;
    let reply = input.wrapping_add(1);
    if !client.disjoint(&service)
        || !trace.starts_with(&format!("increment {input}\r\nStarting increment.\r\n"))
        || !trace.contains("Increment frames: 12 reused\n")
        || !trace.contains(&format!(
            "IPC: task=1 op={RECEIVE_WAIT} status=1 value=0x0\n"
        ))
        || !trace.contains(&format!(
            "IPC: task=2 op={RECEIVE_WAIT} status=0 value=0x{input:x}\n"
        ))
        || !trace.contains(&format!(
            "IPC: task=1 op={RECEIVE} status=0 value=0x{reply:x}\n"
        ))
        || !trace.contains(&format!("Result: {reply}\r\n"))
        || !trace.ends_with("Increment completed.\r\n")
        || trace.contains("Task 3:")
        || trace.contains("Task 4:")
        || trace.contains("FAULT:")
        || trace.contains("PANIC:")
    {
        return Err(format!("increment {input} did not complete with its isolated service").into());
    }
    verify_reclaimed(trace, 1, kernel_root, Some(client.root))?;
    verify_reclaimed(trace, 2, kernel_root, Some(service.root))?;
    Ok(())
}

fn verify_hello(trace: &str, kernel_root: u64, reused: usize) -> Result<()> {
    let task = verify_task_launch_at(trace, 1, TEXT_BASE + 32)?;
    if task.root == kernel_root
        || !trace.starts_with("run hello\r\nStarting hello.\r\n")
        || !trace.ends_with("Program hello completed.\r\n")
        || trace.contains("Task 2:")
        || trace.contains("FAULT:")
        || trace.contains("PANIC:")
        || !trace
            .lines()
            .any(|line| line == format!("Program frames: {reused} reused"))
        || !trace.contains("IPC: task=1 op=1 status=1 value=0x0\n")
        || !trace.contains("Service dispatch: denied task=1\n")
        || !trace.contains("Hello from NovaOS user space!\r\nTask 1 exit:")
        || serial_value(trace, "Task 1 exit: ")?
            != format!(
                "CPL=3 CR3=0x{:x} marker=0x{HELLO_EXIT_MARKER:x} rsp0=verified",
                task.root
            )
    {
        return Err("standalone program did not write and retire as its own task".into());
    }
    verify_reclaimed(trace, 1, kernel_root, Some(task.root))?;
    Ok(())
}

fn verify_launcher(
    trace: &str,
    kernel_root: u64,
    parent_reused: usize,
    first_child_reused: usize,
    faulted: bool,
) -> Result<()> {
    let parent = verify_task_launch(trace, 1)?;
    let child_traces = trace.split("Task spawn: id=").skip(1).collect::<Vec<_>>();
    if parent.root == kernel_root
        || !trace.starts_with("run launcher\r\nStarting launcher.\r\n")
        || serial_value(trace, "Launcher frames: ")? != format!("{parent_reused} reused")
        || !trace.contains("Task 1 exit: CPL=3")
        || !trace.ends_with("Launcher completed.\r\n")
        || child_traces.len() != 2
        || trace.contains("PANIC:")
    {
        return Err("launcher did not finish after waiting for two children".into());
    }
    let state = if faulted { "faulted" } else { "exited" };
    for (offset, child) in child_traces.into_iter().enumerate() {
        let id = 2 + offset;
        let reused = if offset == 0 { first_child_reused } else { 6 };
        let task = verify_task_launch_at(child, 2, TEXT_BASE + 32)?;
        if !parent.disjoint(&task)
            || !child.starts_with(&format!("{id} executable=1 reused={reused}\n"))
            || !child.contains(&format!("Task child: id={id} {state}\n"))
            || faulted != child.contains("User FAULT: task=2 vector=6 ")
            || faulted == child.contains("Hello from NovaOS user space!")
        {
            return Err(format!("unexpected result for launcher child {id}").into());
        }
        verify_reclaimed(child, 2, kernel_root, Some(task.root))?;
    }
    verify_reclaimed(trace, 1, kernel_root, Some(parent.root))?;
    Ok(())
}

// Health prints one byte per gate. A timer may dispatch init between
// bytes. Only reconstruct user text, retaining the raw scheduling evidence.
fn health_online(trace: &str) -> bool {
    trace
        .replace("Task yield: init scheduled id=2\n", "")
        .contains("Health service online.\r\n")
}

#[test]
fn health_output_may_be_preempted_but_must_be_complete() {
    assert!(health_online(
        "Health service onliTask yield: init scheduled id=2\nne.\r\n"
    ));
    assert!(!health_online(
        "Health service onliTask yield: init scheduled id=2\ne.\r\n"
    ));
    assert!(!health_online(
        "Health service onliTask yield: init scheduled id=3\nne.\r\n"
    ));
}

fn verify_init(trace: &str, kernel_root: u64) -> Result<()> {
    let (first, restarted) = trace
        .split_once("Task child: id=3 faulted\n")
        .ok_or("init did not observe the worker fault")?;
    let (restarted, shutdown) = restarted
        .split_once("Task child: id=4 exited\n")
        .ok_or("init did not complete its worker restart")?;
    let (_, restarted) = restarted
        .split_once("Task yield: init scheduled id=2\n")
        .ok_or("the health service did not run while the worker was down")?;
    let init = verify_task_launch(trace, 1)?;
    let health = verify_task_launch(first, 2)?;
    let worker = verify_task_launch(first, 3)?;
    let replacement = verify_task_launch(restarted, 3)?;
    if !trace.starts_with("run init\r\nStarting init.\r\n")
        || serial_value(trace, "Init frames: ")? != "6 reused"
        || !trace.ends_with("Init completed.\r\n")
        || trace.matches("Task 2: CR3=").count() != 1
        || trace.matches("Task spawn: id=").count() != 3
        || trace.matches("User FAULT:").count() != 1
        || !health_online(trace)
        || trace.contains("PANIC:")
        || !first.contains("Task spawn: id=2 executable=2 reused=6\n")
        || !first.contains("Task yield: init scheduled id=2\n")
        || !first.contains("Task spawn: id=3 executable=3 reused=6\n")
        || !first.contains("User FAULT: task=3 vector=6 ")
        || !restarted.contains("Task spawn: id=4 executable=3 reused=6\n")
        || !shutdown.contains("Worker result: 42\r\n")
        || !shutdown.contains("Task yield: init scheduled id=2\n")
        || !shutdown.contains("Task cancel: id=2\n")
        || !init.disjoint(&health)
        || !init.disjoint(&worker)
        || !init.disjoint(&replacement)
        || !health.disjoint(&worker)
        || !health.disjoint(&replacement)
    {
        return Err("init did not supervise the services independently".into());
    }
    verify_reclaimed(first, 3, kernel_root, Some(worker.root))?;
    verify_reclaimed(restarted, 3, kernel_root, Some(replacement.root))?;
    verify_reclaimed(shutdown, 2, kernel_root, Some(health.root))?;
    verify_reclaimed(shutdown, 1, kernel_root, Some(init.root))?;
    let old = CHILD_IPC_BASE + 3 * CHILD_IPC_STRIDE;
    let replacement = CHILD_IPC_BASE + 4 * CHILD_IPC_STRIDE;
    expect_ordered_lines(
        first,
        &[
            &format!("IPC granted: id=3 base=0x{old:x}"),
            &format!(
                "Child IPC: slot=1 op=2 handle=0x{:x} status=1 value=0x0",
                old + 2
            ),
            &format!(
                "Child IPC: slot=2 op=2 handle=0x{:x} status=1 value=0x0",
                old + 2
            ),
            &format!(
                "Child IPC: slot=3 op=2 handle=0x{:x} status=0 value=0xffffffffffffffff",
                old + 2
            ),
            &format!(
                "Child IPC: slot=3 op=1 handle=0x{:x} status=0 value=0x0",
                old + 3
            ),
            &format!("IPC revoked: id=3 base=0x{old:x}"),
        ],
    )?;
    expect_ordered_lines(
        restarted,
        &[
            &format!("IPC granted: id=4 base=0x{replacement:x}"),
            &format!("Child IPC: slot=1 op=1 handle=0x{old:x} status=1 value=0x0"),
            &format!(
                "Child IPC: slot=1 op=2 handle=0x{:x} status=1 value=0x0",
                old + 1
            ),
            &format!(
                "Child IPC: slot=1 op=2 handle=0x{:x} status=3 value=0x0",
                replacement + 1
            ),
            &format!(
                "Child IPC: slot=1 op=1 handle=0x{:x} status=1 value=0x0",
                replacement + 1
            ),
            &format!("Child IPC: slot=3 op=2 handle=0x{replacement:x} status=1 value=0x0"),
            &format!(
                "Child IPC: slot=3 op=2 handle=0x{:x} status=0 value=0x29",
                replacement + 2
            ),
            &format!(
                "Child IPC: slot=3 op=1 handle=0x{:x} status=0 value=0x0",
                replacement + 3
            ),
        ],
    )?;
    expect_ordered_lines(
        shutdown,
        &[
            &format!(
                "Child IPC: slot=1 op=2 handle=0x{:x} status=0 value=0x2a",
                replacement + 1
            ),
            &format!("IPC revoked: id=4 base=0x{replacement:x}"),
            &format!(
                "Child IPC: slot=1 op=2 handle=0x{:x} status=1 value=0x0",
                replacement + 1
            ),
            "Worker result: 42",
        ],
    )?;
    Ok(())
}

/// The supervisor grants one buffer to five workers in turn. Read-write
/// access works, a read-only write faults, revocation and destruction fault a
/// running worker, freed frames return scrubbed, and the supervisor's exit
/// revokes the last grant.
/// The largest buffers the buffer supervisor fits in its shared window after
/// its 2-page and 1-page buffers, as `hello.S` computes it.
const WINDOW_FILL: usize = (nova_abi::buffers::WINDOW_PAGES - 3) / nova_abi::buffers::MAX_PAGES;

fn verify_buffers(trace: &str, kernel_root: u64) -> Result<()> {
    let supervisor = verify_task_launch_at(trace, 1, TEXT_BASE + 0x20)?;
    if !trace.starts_with("run buffers\r\nStarting buffers.\r\n")
        || !trace.ends_with("Buffers completed.\r\n")
        || trace.contains("PANIC:")
        || trace.matches("User FAULT:").count() != 3
    {
        return Err("buffer supervisor did not complete".into());
    }
    let address = serial_value(trace, "Buffer create: address=")?
        .split_once(' ')
        .map(|(address, _)| address.to_owned())
        .ok_or("missing buffer address")?;
    let base = u64::from_str_radix(address.trim_start_matches("0x"), 16)?;
    // Fault lines carry a RIP that depends on the build; keep the rest.
    let lines: Vec<String> = trace
        .lines()
        .map(|line| match line.strip_prefix("User FAULT: CPL=3 ") {
            Some(fault) => {
                let (head, rest) = fault.split_once(" rip=").unwrap_or((fault, ""));
                let tail = rest.split_once(' ').map_or("", |(_, tail)| tail);
                format!("User FAULT: {head} {tail}")
            }
            None => line.to_owned(),
        })
        .collect();
    let fault = |error: u64, offset: u64| {
        format!(
            "User FAULT: vector=14 error=0x{error:x} cr2=0x{:x} rsp0=verified",
            base + offset
        )
    };
    let mut expected = vec![
        "Health service online.".to_owned(),
        format!("Buffer grant: id=3 address=0x{base:x} rights=rw"),
        format!("Buffer release: id=3 address=0x{base:x}"),
        "Task child: id=3 exited".to_owned(),
        format!("Buffer grant: id=4 address=0x{base:x} rights=r"),
        // The read-only worker's first write is its start flag.
        fault(7, 0x18),
        format!("Buffer release: id=4 address=0x{base:x}"),
        "Task child: id=4 faulted".to_owned(),
        format!("Buffer grant: id=5 address=0x{base:x} rights=rw"),
        format!("Buffer revoke: id=5 address=0x{base:x}"),
        fault(4, 0x10),
        "Task child: id=5 faulted".to_owned(),
        format!("Buffer grant: id=6 address=0x{base:x} rights=rw"),
        format!("Buffer destroy: address=0x{base:x} revoked=1 frames=2"),
        fault(4, 0x10),
        "Task child: id=6 faulted".to_owned(),
        format!("Buffer create: address=0x{base:x} pages=2 reused=2"),
        format!(
            "Buffer create: address=0x{:x} pages=1 reused=1",
            base + 0x2000
        ),
        // The largest buffers fill the shared window but one page, which
        // refuses one more (ADR 0101). Their reuse depends on the recycled
        // pool.
    ];
    let largest = (0..WINDOW_FILL).map(|index| base + 0x3000 + index as u64 * 0x4000);
    expected.extend(
        largest
            .clone()
            .map(|address| format!("Buffer create: address=0x{address:x} pages=4 reused=")),
    );
    expected.extend(
        largest.map(|address| format!("Buffer destroy: address=0x{address:x} revoked=0 frames=4")),
    );
    expected.extend([
        format!(
            "Buffer destroy: address=0x{:x} revoked=0 frames=1",
            base + 0x2000
        ),
        format!("Buffer grant: id=7 address=0x{base:x} rights=rw"),
        "Task 1 exit: CPL=3 CR3=0x".to_owned()
            + &format!("{:x} marker=0x4e4f5641 rsp0=verified", supervisor.root),
        format!("Buffer destroy: address=0x{base:x} revoked=1 frames=2"),
        "Task cancel: id=2".to_owned(),
        "Task cancel: id=7".to_owned(),
    ]);
    let mut remaining = lines.iter();
    for line in &expected {
        // A line that ends with "reused=" leaves the count open.
        let matches = |actual: &&String| {
            *actual == line || line.ends_with("reused=") && actual.starts_with(line.as_str())
        };
        if !remaining.any(|actual| matches(&actual)) {
            return Err(format!("missing ordered buffer line {line:?}").into());
        }
    }
    if trace.matches("Buffer release:").count() != 2
        || trace.matches("Buffer revoke:").count() != 1
        || trace.matches("Buffer destroy:").count() != 3 + WINDOW_FILL
    {
        return Err("unexpected buffer revocations".into());
    }
    verify_reclaimed(trace, 1, kernel_root, Some(supervisor.root))?;
    Ok(())
}

fn test_invalid_hello(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "reject")?;
    let boot = guest.prompt(1)?;
    if serial_value(&boot, "Hello ELF rejected: ")? != "unsupported ELF header" {
        return Err("expected invalid hello ELF to be rejected".into());
    }
    let trace = guest.command(b"run hello\r", 1)?;
    if trace != "run hello\r\nProgram hello is unavailable.\r\n" {
        return Err("invalid executable was not rejected at the prompt".into());
    }
    let launch = guest.command(b"run launcher\r", 2)?;
    if launch != "run launcher\r\nLauncher child hello is unavailable.\r\n" {
        return Err("launcher started with an invalid child executable".into());
    }
    let demo = guest.command(b"run\r", 3)?;
    verify_return(&demo, 0, "Task demo completed.")?;
    let root = release::bootstrap_root(&boot)?;
    release::verify_demo(&demo, root)?;
    verify_init(&guest.command(b"run init\r", 4)?, root)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn test_fault(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "recover")?;
    let root = release::bootstrap_root(&guest.prompt(1)?)?;
    for (index, reused) in [0, 24].into_iter().enumerate() {
        let demo = guest.command(b"run\r", index + 1)?;
        verify_return(&demo, reused, "Task demo finished with errors.")?;
        if demo
            .matches("User FAULT: CPL=3 vector=14 error=0x5 ")
            .count()
            != 2
            || demo.contains("PANIC:")
        {
            return Err("expected both faulting clients to retire before console return".into());
        }
        for id in 1..=4 {
            verify_reclaimed(&demo, id, root, None)?;
        }
    }
    let increment = guest.command(b"increment 41\r", 3)?;
    if serial_value(&increment, "Increment frames: ")? != "12 reused"
        || !increment.contains("User FAULT: CPL=3 vector=14 error=0x5 ")
        || !increment.ends_with("Increment finished with errors.\r\n")
        || increment.contains("Task 2:")
        || increment.contains("Result:")
    {
        return Err("faulting increment client did not return to the console".into());
    }
    for id in 1..=2 {
        verify_reclaimed(&increment, id, root, None)?;
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_shell(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "shell")?;
    let root = release::bootstrap_root(&guest.prompt(1)?)?;
    guest.send(b"run shell\r\n")?;
    let starting = guest.prompt_text(SHELL_PROMPT, 1)?;
    let shell = verify_task_launch_at(&starting, 1, EXTENDED_TEXT_BASE)?;
    if !starting.contains("NovaOS user shell.") {
        return Err("shell missed its user-mode startup".into());
    }
    let commands: &[(&[u8], &str)] = &[
        (b"help\r", "run <name> [args]  Run an ELF file"),
        (b"load\r", "Data disk unavailable."),
        ("ж\r".as_bytes(), "Invalid or too long command."),
        (b"lsx\x7f\r", "hello.elf\r\nfault.elf\r\nbroken.elf\r\n"),
        (b"run absent.elf\r", "File not found."),
        (b"run broken.elf\r", "Invalid executable."),
        (
            b"run fault.elf a b c d e f g h i\r",
            "Invalid program arguments.",
        ),
    ];
    for (index, (input, expected)) in commands.iter().enumerate() {
        let trace = guest.command_at_prompt(SHELL_PROMPT, input, index + 1)?;
        if !trace.contains(expected) || trace.contains("Task spawn:") {
            return Err(format!(
                "unexpected shell response for {}",
                String::from_utf8_lossy(input)
            )
            .into());
        }
    }
    const PROBE_TEXT: u64 = 0x5ff000;
    let fault = guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf\r", commands.len() + 1)?;
    let faulty = verify_task_launch_at(&fault, 2, PROBE_TEXT)?;
    if !shell.disjoint(&faulty)
        || !fault.contains("User FAULT: task=2 vector=6 ")
        || !fault.contains("Task child: id=2 faulted\n")
        || !fault.ends_with("Program faulted. Vector 0x0000000000000006\r\n")
    {
        return Err("faulting executable did not return to the shell".into());
    }
    verify_reclaimed_frames(&fault, 2, root, Some(faulty.root), 12)?;
    let failure = guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf\r", commands.len() + 2)?;
    let failed = verify_task_launch_at(&failure, 2, PROBE_TEXT)?;
    if !shell.disjoint(&failed)
        || !failure.contains("Task spawn: id=3 executable=2 reused=12\n")
        || !failure.contains("Task child: id=3 failed\n")
        || !failure.ends_with("Program returned an error. Status 0xfedcba9876543210\r\n")
    {
        return Err("shell lost the child's full exit status".into());
    }
    verify_reclaimed_frames(&failure, 2, root, Some(failed.root), 12)?;
    for (offset, error, address) in [
        (3, 0x7, PROBE_TEXT + 65_536),
        (4, 0x15, 0x4200_1000),
        (5, 0x7, 0x800000),
    ] {
        let trace =
            guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf\r", commands.len() + offset)?;
        let task = verify_task_launch_at(&trace, 2, PROBE_TEXT)?;
        if !shell.disjoint(&task)
            || !trace.contains(&format!("User FAULT: CPL=3 vector=14 error=0x{error:x} "))
            || !trace.contains(&format!(" cr2=0x{address:x} rsp0=verified"))
            || !trace.ends_with("Program faulted. Vector 0x000000000000000e\r\n")
        {
            return Err("general ELF page permissions were not enforced".into());
        }
        verify_reclaimed_frames(&trace, 2, root, Some(task.root), 12)?;
    }
    let completed =
        guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf\r", commands.len() + 6)?;
    let task = verify_task_launch_at(&completed, 2, PROBE_TEXT)?;
    if !completed.contains("Task child: id=7 exited\n")
        || !completed.ends_with("Program exited.\r\n")
    {
        return Err("general ELF or heap resize did not complete successfully".into());
    }
    // A heap page left at exit returns with its directory and leaf
    // (ADR 0106): 12 fixed frames, the page and 2 tables.
    verify_reclaimed_frames(&completed, 2, root, Some(task.root), 15)?;
    for (offset, error, address, frames) in [
        (7, 0x15, nova_abi::user::HEAP_BASE, 15),
        (8, 0x4, nova_abi::user::HEAP_BASE + nova_abi::FRAME_SIZE, 15),
        (9, 0x4, nova_abi::user::HEAP_BASE, 12),
    ] {
        let trace =
            guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf\r", commands.len() + offset)?;
        let task = verify_task_launch_at(&trace, 2, PROBE_TEXT)?;
        if !trace.contains(&format!("User FAULT: CPL=3 vector=14 error=0x{error:x} "))
            || !trace.contains(&format!(" cr2=0x{address:x} rsp0=verified"))
            || !trace.ends_with("Program faulted. Vector 0x000000000000000e\r\n")
        {
            return Err("heap page protections or demand allocation failed".into());
        }
        verify_reclaimed_frames(&trace, 2, root, Some(task.root), frames)?;
    }
    let good = guest.command_at_prompt(SHELL_PROMPT, b"run hello.elf\r", commands.len() + 10)?;
    let app = verify_task_launch_at(&good, 2, TEXT_BASE)?;
    if !shell.disjoint(&app)
        || !good.contains("Task spawn: id=11 executable=1 reused=6\n")
        || !without_child_wait(&good, 11).contains("Hello from a RAM filesystem program!\r\n")
        || !good.contains("Task child: id=11 exited\n")
        || !good.ends_with("Program exited.\r\n")
    {
        return Err("shell failed to run a valid executable after a fault".into());
    }
    verify_reclaimed(&good, 2, root, Some(app.root))?;
    let arguments = guest.command_at_prompt(
        SHELL_PROMPT,
        b"run fault.elf  alpha   beta\r",
        commands.len() + 11,
    )?;
    let task = verify_task_launch_at(&arguments, 2, PROBE_TEXT)?;
    if !arguments.contains("fault.elf|alpha|beta\r\n")
        || !arguments.contains("Task child: id=12 exited\n")
        || !arguments.ends_with("Program exited.\r\n")
    {
        return Err("child did not receive the expected argument vector".into());
    }
    verify_reclaimed_frames(&arguments, 2, root, Some(task.root), 12)?;
    let allocated =
        guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf heap\r", commands.len() + 12)?;
    let task = verify_task_launch_at(&allocated, 2, PROBE_TEXT)?;
    if !allocated.contains("Heap allocator OK\r\n")
        || !allocated.contains("Task child: id=13 exited\n")
        || !allocated.ends_with("Program exited.\r\n")
    {
        return Err("Rust allocator probe did not succeed".into());
    }
    verify_reclaimed_frames(&allocated, 2, root, Some(task.root), 12)?;
    let no_disk = guest.command_at_prompt(
        SHELL_PROMPT,
        b"run fault.elf file alpha.txt\r",
        commands.len() + 13,
    )?;
    if !no_disk.contains("Data disk unavailable.\r\n")
        || !no_disk.ends_with("Program returned an error. Status 0x0000000000000001\r\n")
    {
        return Err("a user program did not report the missing disk".into());
    }
    let lines =
        guest.command_at_prompt(SHELL_PROMPT, b"run fault.elf lines\r", commands.len() + 14)?;
    verify_whole_lines(&lines)?;
    guest.send(b"exit\r")?;
    let closed = guest.prompt(2)?;
    verify_reclaimed(&closed, 1, root, Some(shell.root))?;
    if !closed.contains("Shell closed.\r\nnova> ") {
        return Err("shell exit did not restore the boot console".into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    test_idle_shell(disk)
}

pub fn test_idle_shell(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "idle-shell")?;
    guest.prompt(1)?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    let probe = guest.command(b"idle-wakes\r", 1)?;
    let wakes = domains::numbers_after(&probe, "Boot console wakes: ")?;
    if wakes.first().copied().unwrap_or(0) < 50 {
        return Err(format!("boot wait did not wake periodically: {wakes:?}").into());
    }
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    std::thread::sleep(std::time::Duration::from_secs(30));
    let response = guest.command_at_prompt(SHELL_PROMPT, b"ls\r", 1)?;
    if !response.contains("hello.elf") {
        return Err("serial input after halt".into());
    }
    let closed = guest.command(b"exit\r", 2)?;
    let values = domains::numbers_after(&closed, "CPU time: tasks were charged ")?;
    let [charged, 0, 0, 0, elapsed, ..] = values[..] else {
        return Err("idle shell accounting".into());
    };
    let rolls = domains::numbers_after(&closed, "CPU limits: ")?;
    if elapsed < 20_000_000 || charged > elapsed / 20 || rolls.first().copied().unwrap_or(0) < 100 {
        return Err(format!("idle shell charged {charged}/{elapsed} us, periods {rolls:?}").into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

/// Removes a per-run disk image and its lock file when a test returns,
/// including on failure. Persistent disks keep their lock file because
/// unlinking it would let a later locker miss a current holder.
struct Scratch(PathBuf);

impl Scratch {
    fn new(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let mut lock = self.0.clone().into_os_string();
        lock.push(".nova.lock");
        for path in [self.0.as_os_str(), lock.as_os_str()] {
            let _ = fs::remove_file(path);
        }
    }
}

/// Milestone 089: each of the probe's 64 long lines arrives whole, and the
/// kernel's reports during the run start their own lines.
fn verify_whole_lines(trace: &str) -> Result<()> {
    const PATTERN: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWX";
    for number in 0..64 {
        let line = format!("\nLine {number:02}: {PATTERN}\r\n");
        if !trace.contains(&line) {
            return Err(format!("console line {number} was split or lost").into());
        }
    }
    for report in ["Task wait: ", "Task child: ", "Task 2 exit: "] {
        if !trace.contains(report) {
            return Err(format!("missing kernel report {report:?}").into());
        }
        if trace
            .match_indices(report)
            .any(|(index, _)| !trace[..index].ends_with('\n'))
        {
            return Err(format!("kernel report {report:?} split a console line").into());
        }
    }
    // The kernel validates a whole piece before printing any of it.
    if trace.contains("Unprinted") || !trace.contains("\nInvalid text was refused whole.\r\n") {
        return Err("a rejected console write printed part of its text".into());
    }
    if !trace.contains("Task child: id=15 exited\n") || !trace.ends_with("Program exited.\r\n") {
        return Err("the line probe did not exit cleanly".into());
    }
    Ok(())
}

fn test_storage(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let data_path = disk.with_extension(format!("storage-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&data_path);
    let backing = storage::prepare(&data_path)?;
    let mut writer = Guest::start_with_storage(disk, "storage-write", Some(&backing))?;
    writer.prompt(1)?;
    writer.send(b"run shell\r")?;
    writer.prompt_text(SHELL_PROMPT, 1)?;
    let empty = writer.command_at_prompt(SHELL_PROMPT, b"run fault.elf list-files\r", 1)?;
    if !empty.contains("No saved files.\r\n") || !empty.ends_with("Program exited.\r\n") {
        return Err("an application did not see the empty directory".into());
    }
    let commands: &[(&[u8], &str)] = &[
        (b"load\r", "No saved note.\r\n"),
        (b"save\r", "Usage: save <text>\r\n"),
        (b"save first note\r", "Saved.\r\n"),
        (b"save persisted note after reboot\r", "Saved.\r\n"),
        (b"files\r", "No saved files.\r\n"),
        (b"write alpha.txt original text\r", "Written.\r\n"),
        (b"write beta.txt second file\r", "Written.\r\n"),
        (b"write obsolete.txt remove this\r", "Written.\r\n"),
        (b"write alpha.txt latest  file text\r", "Written.\r\n"),
        (
            b"append alpha.txt second line is longer than before\r",
            "Appended.\r\n",
        ),
        (
            b"append alpha.txt third line persists across boots\r",
            "Appended.\r\n",
        ),
        (b"rm obsolete.txt\r", "Removed.\r\n"),
        (
            b"append obsolete.txt stays deleted\r",
            "Saved file not found.\r\n",
        ),
        (b"write ../invalid.txt rejected\r", "Invalid file name.\r\n"),
        (b"write beta.txt\r", "Usage: write <name> <text>\r\n"),
        (b"files\r", "alpha.txt\r\nbeta.txt\r\n"),
    ];
    for (index, (input, expected)) in commands.iter().enumerate() {
        let trace = writer.command_at_prompt(SHELL_PROMPT, input, index + 2)?;
        if !trace.ends_with(expected) {
            return Err(format!("unexpected data disk write response: {trace:?}").into());
        }
    }
    let denied = "Program returned an error. Status 0x0000000000000001\r\n";
    let child_writes: &[(&[u8], &str, &str)] = &[
        (
            b"run fault.elf write-file gamma.txt\r",
            "File write access denied.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf write-file gamma.txt\r",
            "Written by child.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf fail-writer\r",
            "User FAULT:",
            "Program faulted. Vector 0x0000000000000006\r\n",
        ),
        (
            b"run fault.elf rewrite-file gamma.txt\r",
            "File write access denied.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf rewrite-file gamma.txt\r",
            "Written by child.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf bad-write gamma.txt\r",
            "Invalid write rejected.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"write drop.txt temporary\r",
            "Written.\r\n",
            "Written.\r\n",
        ),
        (
            b"run fault.elf remove drop.txt\r",
            "File write access denied.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf remove drop.txt\r",
            "Removed.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf remove drop.txt\r",
            "Saved file not found.\r\n",
            denied,
        ),
        (
            b"write move.txt keep this\r",
            "Written.\r\n",
            "Written.\r\n",
        ),
        (
            b"run fault.elf rename move.txt moved.txt\r",
            "File write access denied.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf rename move.txt beta.txt\r",
            "Destination already exists.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf rename move.txt moved.txt\r",
            "Renamed.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf large-file wide.txt\r",
            "Written by child.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf patch wide.txt 0 DENIED\r",
            "File write access denied.\r\n",
            denied,
        ),
        (
            b"run-write fault.elf patch wide.txt 511 EDGE\r",
            "Patched.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf patch wide.txt 1200 OK\r",
            "Patched.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run-write fault.elf patch wide.txt 1203 BAD\r",
            "Offset is past the end of the file.\r\n",
            denied,
        ),
    ];
    for (index, (command, output, outcome)) in child_writes.iter().enumerate() {
        let trace = writer.command_at_prompt(SHELL_PROMPT, command, commands.len() + 2 + index)?;
        if !trace.contains(output) || !trace.ends_with(outcome) {
            return Err(format!("unexpected application file write response: {trace:?}").into());
        }
    }
    writer.send(b"exit\r")?;
    writer.prompt(2)?;
    writer.send(b"halt\r")?;
    writer.exit(59)?;

    let mut reader = Guest::start_with_storage(disk, "storage-read", Some(&backing))?;
    reader.prompt(1)?;
    reader.send(b"run shell\r")?;
    reader.prompt_text(SHELL_PROMPT, 1)?;
    let reads: &[(&[u8], &str)] = &[
        (b"load\r", "load\r\npersisted note after reboot\r\n"),
        (
            b"files\r",
            "files\r\nalpha.txt\r\nbeta.txt\r\ngamma.txt\r\nmoved.txt\r\nwide.txt\r\n",
        ),
        (
            b"cat alpha.txt\r",
            "cat alpha.txt\r\nlatest  file text\r\nsecond line is longer than before\r\nthird line persists across boots\r\n",
        ),
        (b"cat beta.txt\r", "cat beta.txt\r\nsecond file\r\n"),
        (
            b"cat gamma.txt\r",
            "cat gamma.txt\r\nReplaced by child\r\nStill here after reboot\r\n",
        ),
        (
            b"cat obsolete.txt\r",
            "cat obsolete.txt\r\nSaved file not found.\r\n",
        ),
        (b"cat moved.txt\r", "cat moved.txt\r\nkeep this\r\n"),
        (
            b"cat move.txt\r",
            "cat move.txt\r\nSaved file not found.\r\n",
        ),
        (
            b"cat drop.txt\r",
            "cat drop.txt\r\nSaved file not found.\r\n",
        ),
    ];
    for (index, (input, expected)) in reads.iter().enumerate() {
        let trace = reader.command_at_prompt(SHELL_PROMPT, input, index + 1)?;
        if trace != *expected {
            return Err(format!("data disk did not retain the expected state: {trace:?}").into());
        }
    }
    let hello = reader.command_at_prompt(SHELL_PROMPT, b"run hello.elf\r", reads.len() + 1)?;
    let hello = without_child_wait(&hello, 2);
    if !hello.contains("Hello from a RAM filesystem program!")
        || !hello.ends_with("Program exited.\r\n")
    {
        return Err("a shell child did not remain isolated from the attached disk".into());
    }
    let wide_text = format!("{}EDGE{}OK\r\n", "Z".repeat(511), "Z".repeat(685));
    let child_reads: &[(&[u8], &str, &str)] = &[
        (
            b"run fault.elf file wide.txt\r",
            &wide_text,
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf list-files\r",
            "alpha.txt 84 bytes\r\nbeta.txt 11 bytes\r\ngamma.txt 41 bytes\r\nmoved.txt 9 bytes\r\nwide.txt 1202 bytes\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf file alpha.txt\r",
            "latest  file text\r\nsecond line is longer than before\r\nthird line persists across boots\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf file obsolete.txt\r",
            "Saved file not found.\r\n",
            "Program returned an error. Status 0x0000000000000001\r\n",
        ),
        (
            b"run fault.elf small-file beta.txt\r",
            "Short buffer rejected.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf read-range beta.txt\r",
            "Partial reads and EOF verified.\r\n",
            "Program exited.\r\n",
        ),
        (
            b"run fault.elf chunk-limit wide.txt\r",
            "Read capped at one chunk.\r\n",
            "Program exited.\r\n",
        ),
    ];
    for (index, (command, output, outcome)) in child_reads.iter().enumerate() {
        let trace = reader.command_at_prompt(SHELL_PROMPT, command, reads.len() + 2 + index)?;
        let trace = without_child_wait(&trace, index + 3);
        if !trace.contains(output) || !trace.ends_with(outcome) {
            return Err(format!("unexpected user file read response: {trace:?}").into());
        }
    }
    let shell_read = reader.command_at_prompt(
        SHELL_PROMPT,
        b"cat beta.txt\r",
        reads.len() + 2 + child_reads.len(),
    )?;
    if shell_read != "cat beta.txt\r\nsecond file\r\n" {
        return Err("user file reads changed the shell storage state".into());
    }
    reader.send(b"exit\r")?;
    reader.prompt(2)?;
    reader.send(b"halt\r")?;
    reader.exit(59)?;
    fs::remove_file(backing)?;
    Ok(())
}

fn test_storage_migration(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let data_path = disk.with_extension(format!("migration-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&data_path);
    let backing = storage::prepare(&data_path)?;
    // A packed FS2 directory generated by the previous format, with generation 7.
    let mut legacy = [0; SECTOR_BYTES];
    legacy[..8].copy_from_slice(b"NOVA-FS2");
    legacy[8] = 7;
    legacy[16..20].copy_from_slice(&[1, 10, 15, 0]);
    legacy[20..30].copy_from_slice(b"legacy.txt");
    legacy[30..45].copy_from_slice(b"from old format");
    legacy[508..].copy_from_slice(&0xb4b9_a09f_u32.to_le_bytes());
    write_test_sector(&backing, LEGACY_DIRECTORY_SECTORS[0], &legacy)?;

    let mut writer = Guest::start_with_storage(disk, "storage-migrate", Some(&backing))?;
    writer.prompt(1)?;
    writer.send(b"run shell\r")?;
    writer.prompt_text(SHELL_PROMPT, 1)?;
    for (index, (command, expected)) in [
        (b"cat legacy.txt\r".as_slice(), "from old format\r\n"),
        (b"append legacy.txt migrated copy\r", "Appended.\r\n"),
        (b"append legacy.txt newest copy\r", "Appended.\r\n"),
        (
            b"cat legacy.txt\r",
            "from old format\r\nmigrated copy\r\nnewest copy\r\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if !writer
            .command_at_prompt(SHELL_PROMPT, command, index + 1)?
            .ends_with(expected)
        {
            return Err("FS2 migration lost the old contents or the latest write".into());
        }
    }
    writer.send(b"exit\r")?;
    writer.prompt(2)?;
    writer.send(b"halt\r")?;
    writer.exit(59)?;

    // Corrupt the newest payload while keeping its catalog intact.
    let torn_sector = CATALOG_SECTORS[1] + 1;
    write_test_sector(&backing, torn_sector, &[0; SECTOR_BYTES])?;
    let mut reader = Guest::start_with_storage(disk, "storage-recover", Some(&backing))?;
    reader.prompt(1)?;
    reader.send(b"run shell\r")?;
    reader.prompt_text(SHELL_PROMPT, 1)?;
    let recovered = reader.command_at_prompt(SHELL_PROMPT, b"cat legacy.txt\r", 1)?;
    if recovered != "cat legacy.txt\r\nfrom old format\r\nmigrated copy\r\n" {
        return Err("a torn FS4 payload did not recover the previous generation".into());
    }
    reader.send(b"exit\r")?;
    reader.prompt(2)?;
    reader.send(b"halt\r")?;
    reader.exit(59)?;
    fs::remove_file(backing)?;
    Ok(())
}

pub fn test_network(disk: &Path) -> Result<()> {
    let mut command = qemu(disk, 128)?;
    crate::attach_network(&mut command, crate::DEFAULT_NETWORK);
    let mut guest = Guest::start_configured(command, disk, "network", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"net\r", 1)?;
    let adapter = serial_value(&trace, "Virtio net ")?;
    if !adapter.starts_with("00:") || !adapter.ends_with(" MAC 52:54:00:12:34:57, link up") {
        return Err(format!("unexpected network adapter: {trace:?}").into());
    }
    for prompt in 2..=3 {
        let trace = guest.command(b"net probe\r", prompt)?;
        if !trace.ends_with("Virtio net: two ARP replies from 10.0.2.2 at 52:55:0a:00:02:02.\r\n") {
            return Err(format!("unexpected Ethernet probe: {trace:?}").into());
        }
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_ipv4(disk: &Path) -> Result<()> {
    let mut command = qemu(disk, 128)?;
    crate::attach_network(
        &mut command,
        "user,id=nova-net,restrict=on,net=192.0.2.0/27,host=192.0.2.2,dhcpstart=192.0.2.9",
    );
    let mut guest = Guest::start_configured(command, disk, "ipv4", false)?;
    guest.prompt(1)?;
    for prompt in 1..=2 {
        let trace = guest.command(b"net ipv4\r", prompt)?;
        if !trace.ends_with(
            "IPv4: 192.0.2.9/27 from DHCP server 192.0.2.2.\r\nIPv4: ICMP echo reply from 192.0.2.2.\r\n",
        ) {
            return Err(format!("unexpected DHCP or ICMP exchange: {trace:?}").into());
        }
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_udp(disk: &Path) -> Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let port = socket.local_addr()?.port();
    let mut command = qemu(disk, 128)?;
    crate::attach_network(&mut command, crate::HOST_NETWORK);
    let mut guest = Guest::start_configured(command, disk, "udp", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"net ipv4\r", 1)?;
    if !trace.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("unexpected initial network configuration: {trace:?}").into());
    }
    let invalid = guest.command(format!("net peer 10.0.2.255:{port}\r").as_bytes(), 2)?;
    if !invalid.ends_with("Choose a reachable unicast peer after net ipv4.\r\n") {
        return Err(format!("broadcast UDP peer was accepted: {invalid:?}").into());
    }
    let reply = guest.command(format!("net peer 10.0.2.2:{port}\r").as_bytes(), 3)?;
    if !reply.ends_with(&format!("UDP peer: 10.0.2.2:{port}.\r\n")) {
        return Err(format!("unexpected UDP peer: {reply:?}").into());
    }
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let before = guest.command_at_prompt(SHELL_PROMPT, b"run udp.elf first-denied\r", 1)?;
    if !before.contains("UDP access denied.\r\n") {
        return Err(format!("UDP access before grant: {before:?}").into());
    }
    guest.send(b"run-net udp.elf nova\r")?;
    let mut data = [0; 512];
    let (length, source) = socket.recv_from(&mut data)?;
    if &data[..length] != b"nova" {
        return Err(format!("unexpected guest datagram: {:?}", &data[..length]).into());
    }
    socket.send_to(b"from host", source)?;
    let reply = guest.prompt_text(SHELL_PROMPT, 3)?;
    if !reply.contains("UDP reply: from host\r\n") {
        return Err(format!("guest did not receive UDP reply: {reply:?}").into());
    }
    let after = guest.command_at_prompt(SHELL_PROMPT, b"run udp.elf second-denied\r", 3)?;
    if !after.contains("UDP access denied.\r\n") {
        return Err(format!("UDP access after grant: {after:?}").into());
    }
    socket.set_nonblocking(true)?;
    let mut unexpected = [0; 512];
    if !matches!(socket.recv_from(&mut unexpected), Err(error) if error.kind() == ErrorKind::WouldBlock)
    {
        return Err("an ungranted task sent an extra datagram".into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(5)?;
    let config = guest.command(b"net config\r", 5)?;
    if !config.contains("IPv4 configuration: 10.0.2.15/24 via DHCP server 10.0.2.2.\r\n")
        || !config.ends_with(&format!("UDP peer: 10.0.2.2:{port}.\r\n"))
    {
        return Err(format!("configuration did not survive the shell: {config:?}").into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

struct RoutedFixture(Child);

impl Drop for RoutedFixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn test_routed_udp(disk: &Path) -> Result<()> {
    let mut fixture = RoutedFixture(
        Command::new("python3")
            .args(["-I", "-u", "-c", include_str!("routed_network_fixture.py")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let stdout = fixture
        .0
        .stdout
        .take()
        .ok_or("missing network fixture output")?;
    let port = crate::fixture_line(stdout)?.trim().parse::<u16>()?;
    let mut command = qemu(disk, 128)?;
    crate::attach_network(
        &mut command,
        &format!("socket,id=nova-net,connect=127.0.0.1:{port}"),
    );
    let mut guest = Guest::start_configured(command, disk, "routed-udp", false)?;
    guest.prompt(1)?;
    let boot = guest.command(b"net ipv4\r", 1)?;
    if !boot.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("unexpected network setup: {boot:?}").into());
    }
    let resolved = guest.command(b"net lookup peer.nova.test\r", 2)?;
    if !resolved.ends_with("DNS: peer.nova.test = 203.0.113.7.\r\n") {
        return Err(format!("unexpected DNS answer: {resolved:?}").into());
    }
    let peer = guest.command(b"net peer Peer.Nova.Test:9900\r", 3)?;
    if !peer.ends_with("UDP peer: 203.0.113.7:9900.\r\n") {
        return Err(format!("unexpected routed UDP peer: {peer:?}").into());
    }
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let reply = guest.command_at_prompt(SHELL_PROMPT, b"run-net udp.elf nova\r", 1)?;
    if !reply.contains("UDP reply: via gateway\r\n") {
        return Err(format!("off-link application exchange failed: {reply:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(5)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_tcp(disk: &Path) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let mut command = qemu(disk, 128)?;
    crate::attach_network(&mut command, crate::HOST_NETWORK);
    let mut guest = Guest::start_configured(command, disk, "tcp", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"net ipv4\r", 1)?;
    if !trace.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("unexpected initial TCP network configuration: {trace:?}").into());
    }
    guest.command(format!("net peer 10.0.2.2:{port}\r").as_bytes(), 2)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let denied = guest.command_at_prompt(SHELL_PROMPT, b"run-net tcp.elf denied\r", 1)?;
    if !denied.contains("TCP access denied.\r\n") {
        return Err(format!("UDP grant allowed TCP: {denied:?}").into());
    }
    guest.send(b"run-tcp tcp.elf nova\r")?;
    let mut stream = accept_tcp(&listener)?;
    stream.set_nodelay(true)?;
    let mut request = Vec::new();
    (&mut stream).take(513).read_to_end(&mut request)?;
    if request != b"nova" {
        return Err(format!("unexpected TCP request: {request:?}").into());
    }
    stream.write_all(b"from ")?;
    thread::sleep(Duration::from_millis(30));
    stream.write_all(b"host")?;
    stream.shutdown(Shutdown::Write)?;
    let trace = guest.prompt_text(SHELL_PROMPT, 3)?;
    if !trace.contains("TCP reply: from host\r\n") {
        return Err(format!("guest did not receive the complete TCP reply: {trace:?}").into());
    }
    drop(listener);
    let reset = guest.command_at_prompt(SHELL_PROMPT, b"run-tcp tcp.elf again\r", 3)?;
    if !reset.contains("TCP connection reset.\r\n") {
        return Err(format!("closed port did not return TCP reset: {reset:?}").into());
    }
    let denied = guest.command_at_prompt(SHELL_PROMPT, b"run tcp.elf denied\r", 4)?;
    if !denied.contains("TCP access denied.\r\n") {
        return Err(format!("TCP grant outlived the child: {denied:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn accept_tcp(listener: &TcpListener) -> Result<TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(format!("did not accept guest TCP: {error}").into()),
        }
    };
    // macOS can inherit nonblocking mode from the polling listener.
    // A timeout alone does not make read_to_end wait for the guest FIN.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    Ok(stream)
}

pub fn test_tcp_stream(disk: &Path) -> Result<()> {
    const SEND_BYTES: usize = 4096;
    const REPLY_BYTES: usize = 8192;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let mut command = qemu(disk, 128)?;
    crate::attach_network(&mut command, crate::HOST_NETWORK);
    let mut guest = Guest::start_configured(command, disk, "tcp-stream", false)?;
    guest.prompt(1)?;
    let configured = guest.command(b"net ipv4\r", 1)?;
    if !configured.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("stream network setup failed: {configured:?}").into());
    }
    guest.command(format!("net peer 10.0.2.2:{port}\r").as_bytes(), 2)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    for (command, expected, prompts) in [
        (
            b"run-tcp stream.elf fault\r".as_slice(),
            "Program faulted.",
            2,
        ),
        (
            b"run-tcp stream.elf exit-open\r".as_slice(),
            "Program exited.",
            3,
        ),
    ] {
        guest.send(command)?;
        let mut stream = accept_tcp(&listener)?;
        let trace = guest.prompt_text(SHELL_PROMPT, prompts)?;
        if !trace.contains(expected) {
            return Err(format!("unexpected stream owner retirement: {trace:?}").into());
        }
        match stream.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            other => return Err(format!("retired task kept the TCP stream open: {other:?}").into()),
        }
    }
    guest.send(format!("run-tcp stream.elf {SEND_BYTES}\r").as_bytes())?;
    let mut stream = accept_tcp(&listener)?;
    let mut request = Vec::new();
    (&mut stream)
        .take((SEND_BYTES + 1) as u64)
        .read_to_end(&mut request)?;
    let expected: Vec<_> = (0..SEND_BYTES).map(|i| b'a' + (i % 26) as u8).collect();
    if request != expected {
        return Err(format!(
            "large guest TCP request differed at length {}",
            request.len()
        )
        .into());
    }
    let reply: Vec<_> = (0..REPLY_BYTES).map(|i| b'A' + (i % 26) as u8).collect();
    let checksum = reply.iter().fold(0x811c9dc5u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x1000193)
    });
    stream.write_all(&reply)?;
    stream.shutdown(Shutdown::Write)?;
    let trace = guest.prompt_text(SHELL_PROMPT, 4)?;
    let expected = format!(
        "TCP stream sent {SEND_BYTES} bytes, received {REPLY_BYTES} bytes, checksum {checksum:08x}.\r\n"
    );
    if !trace.contains(&expected) {
        return Err(format!("large TCP reply did not match: {trace:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_https() -> Result<()> {
    let fixture = crate::https::Fixture::start()?;
    fs::create_dir_all(crate::OUTPUT)?;
    let executable = Path::new(crate::OUTPUT).join("https.elf");
    crate::https::build(&fixture.root(), &executable)?;
    let disk = crate::image_with_apps(Some("serial-console-https-probe"), &[executable])?;
    let mut command = qemu(&disk, 128)?;
    crate::attach_network(&mut command, crate::HOST_NETWORK);
    let mut guest = Guest::start_configured(command, &disk, "https", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"net ipv4\r", 1)?;
    if !trace.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("HTTPS network setup: {trace:?}").into());
    }
    guest.command(
        format!("net peer 10.0.2.2:{}\r", fixture.trusted_port).as_bytes(),
        2,
    )?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let rejected = guest.command_at_prompt(
        SHELL_PROMPT,
        b"run-tcp https.elf other.nova.test /package\r",
        1,
    )?;
    if !rejected.contains("HTTPS: server certificate rejected.\r\n") {
        return Err(format!("wrong certificate name was not rejected: {rejected:?}").into());
    }
    let trusted = guest.command_at_prompt(
        SHELL_PROMPT,
        b"run-tcp https.elf packages.nova.test /package\r",
        2,
    )?;
    if !trusted.contains("HTTPS: 7000 bytes, SHA-256 b52fc47c3e3876dd7e7d7ec3f8b52d678782a6342011e53462231b36864c8174\r\n")
    {
        return Err(format!("trusted HTTPS transfer failed: {trusted:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.command(
        format!("net peer 10.0.2.2:{}\r", fixture.rogue_port).as_bytes(),
        4,
    )?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 4)?;
    let rejected = guest.command_at_prompt(
        SHELL_PROMPT,
        b"run-tcp https.elf packages.nova.test /package\r",
        4,
    )?;
    if !rejected.contains("HTTPS: server certificate rejected.\r\n") {
        return Err(format!("untrusted HTTPS root was not rejected: {rejected:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(6)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_repository(echo: &Path) -> Result<()> {
    use crate::repository::{self, Scratch, Validity};

    let fixture = crate::https::Fixture::start()?;
    let keys = Scratch::new()?;
    let key = repository::test_key(&keys, "repo.key")?;
    let public = repository::public_pem(&keys, &key, "repo.pem")?;
    let package = crate::package::encode(echo, "echo", "1.0.0".parse()?)?;
    let input = fixture.path("echo.npkg");
    fs::write(&input, &package)?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs();
    let published = fixture.path("published");
    repository::build(
        &published,
        &key,
        core::slice::from_ref(&input),
        Some(Validity {
            from: now - 60,
            until: now + 3600,
        }),
    )?;
    let expired = fixture.path("expired");
    repository::build(
        &expired,
        &key,
        &[input],
        Some(Validity {
            from: now - 3600,
            until: now - 60,
        }),
    )?;
    let index = published.join("index.nri");
    let valid_index = fs::read(&index)?;
    let mut bad_index = valid_index.clone();
    bad_index[0] ^= 1;
    let payload = published.join("echo-1.0.0.npkg");
    let mut bad_package = package.clone();
    *bad_package
        .last_mut()
        .ok_or("empty repository fixture package")? ^= 1;

    fs::create_dir_all(crate::OUTPUT)?;
    let executable = Path::new(crate::OUTPUT).join("repo.elf");
    crate::https::build_repository(&fixture.root(), &public, &executable)?;
    let image = crate::image_with_apps(Some("serial-console-repository-probe"), &[executable])?;
    let backing = storage::prepare(&fixture.path("data.img"))?;
    let mut guest = open_repository_shell(
        &image,
        "https-repository",
        &backing,
        fixture.trusted_port,
        false,
    )?;

    let download = b"run-repo repo.elf packages.nova.test echo 1.0.0 inbox.npkg\r";
    let mut prompt = 1;
    let mut check = |command: &[u8], expected: &str| -> Result<()> {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, prompt)?;
        prompt += 1;
        if !trace.contains(expected) {
            return Err(format!("guest repository expected {expected:?}: {trace:?}").into());
        }
        Ok(())
    };
    check(
        b"run-tcp repo.elf packages.nova.test echo 1.0.0 inbox.npkg\r",
        "Repository: package staging failed.\r\n",
    )?;
    fs::write(&index, bad_index)?;
    check(download, "Repository: invalid index signature.\r\n")?;
    fs::copy(expired.join("index.nri"), &index)?;
    check(download, "Repository: repository index has expired.\r\n")?;
    fs::write(&index, valid_index)?;
    fs::write(&payload, &bad_package[..bad_package.len() - 1])?;
    check(
        download,
        "Repository: invalid, incomplete or unsupported HTTP response.\r\n",
    )?;
    fs::write(&payload, bad_package)?;
    check(
        download,
        "Repository: package SHA-256 does not match the signed index.\r\n",
    )?;
    check(b"pkg install inbox.npkg\r", "Saved file not found.\r\n")?;
    fs::write(&payload, package)?;
    check(download, "Repository: staged echo 1.0.0 as inbox.npkg.\r\n")?;
    check(b"pkg install inbox.npkg\r", "Package installed.\r\n")?;
    let trace =
        guest.command_at_prompt(SHELL_PROMPT, b"pkg run echo guest repository\r", prompt)?;
    if !repository_launch_ok(&trace) {
        return Err(format!("guest repository package launch: {trace:?}").into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    check_package_commands(
        &image,
        &backing,
        "repository-reboot",
        &[(
            b"pkg run echo persisted repository\r",
            "persisted repository\r\nProgram exited.\r\n",
        )],
    )
}

fn open_repository_shell(
    image: &Path,
    case: &str,
    backing: &Path,
    port: u16,
    writable: bool,
) -> Result<Guest> {
    let mut command = qemu(image, 128)?;
    if writable {
        storage::attach_vfs(&mut command, backing)?;
    } else {
        storage::attach(&mut command, backing)?;
    }
    crate::attach_network(&mut command, crate::HOST_NETWORK);
    let mut guest = Guest::start_configured(command, image, case, false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"net ipv4\r", 1)?;
    if !trace.ends_with("IPv4: ICMP echo reply from 10.0.2.2.\r\n") {
        return Err(format!("repository network setup: {trace:?}").into());
    }
    guest.command(format!("net peer 10.0.2.2:{}\r", port).as_bytes(), 2)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;

    Ok(guest)
}

pub fn test_repository_dependencies(echo: &Path, writable: bool) -> Result<()> {
    use crate::repository::{self, Scratch, Validity};
    use nova_abi::package::{Dependencies, Dependency};

    let fixture = crate::https::Fixture::start()?;
    let keys = Scratch::new()?;
    let key = repository::test_key(&keys, "repo.key")?;
    let public = repository::public_pem(&keys, &key, "repo.pem")?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs();
    let validity = Some(Validity {
        from: now - 60,
        until: now + 3600,
    });
    let encode = |input: &str, name: &str, version: &str, needs: &[(&str, &str)]| -> Result<_> {
        let needs = needs
            .iter()
            .map(|(name, version)| Dependency::new(name, version.parse()?).map_err(Into::into))
            .collect::<Result<Vec<_>>>()?;
        let path = fixture.path(input);
        fs::write(
            &path,
            crate::package::encode_with_dependencies(
                echo,
                name,
                version.parse()?,
                Dependencies::new(name, needs)?,
            )?,
        )?;
        Ok(path)
    };
    let app = encode(
        "app.npkg",
        "app",
        "1.0.0",
        &[("helper", "1.0.0"), ("base", "1.0.0")],
    )?;
    let helper = encode("helper.npkg", "helper", "1.0.0", &[("base", "1.1.0")])?;
    let cycle = encode("cycle-helper.npkg", "helper", "1.0.0", &[("app", "1.0.0")])?;
    let older = encode("older.npkg", "base", "1.0.0", &[])?;
    let candidate = encode("candidate.npkg", "base", "1.1.0", &[])?;
    let latest = encode("latest.npkg", "base", "1.10.0", &[])?;
    let published = fixture.path("published");
    let missing = fixture.path("missing");
    let cyclic = fixture.path("cyclic");
    let valid = fixture.path("valid");
    repository::build(&missing, &key, core::slice::from_ref(&app), validity)?;
    repository::build(&cyclic, &key, &[app.clone(), cycle], validity)?;
    repository::build(&valid, &key, &[app, helper, candidate, latest], validity)?;
    fs::rename(&missing, &published)?;

    fs::create_dir_all(crate::OUTPUT)?;
    let executable = Path::new(crate::OUTPUT).join("repo.elf");
    crate::https::build_repository(&fixture.root(), &public, &executable)?;
    let image = crate::image_with_apps(Some("serial-console-repository-probe"), &[executable])?;
    let mut backing = fixture.path("data.img");
    let case = if writable {
        crate::vfs_disk::create(&backing, crate::vfs_disk::Format::Raw)?;
        for (filename, name) in [("extra-a.npkg", "extra-a"), ("extra-b.npkg", "extra-b")] {
            let package = encode(filename, name, "1.0.0", &[])?;
            storage::store_binary(&backing, filename, &fs::read(package)?)?;
        }
        "vfs-repository"
    } else {
        backing = storage::prepare(&backing)?;
        "repository-dependencies"
    };
    storage::store_binary(&backing, "base-old.npkg", &fs::read(older)?)?;
    let mut guest = open_repository_shell(&image, case, &backing, fixture.trusted_port, writable)?;

    let install = b"run-repo repo.elf packages.nova.test app 1.0.0\r";
    let mut prompt = 1;
    let mut check = |command: &[u8], expected: &str| -> Result<()> {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, prompt)?;
        prompt += 1;
        if !trace.contains(expected) {
            return Err(format!("repository dependencies expected {expected:?}: {trace:?}").into());
        }
        Ok(())
    };
    check(b"pkg install base-old.npkg\r", "Package installed.\r\n")?;
    check(
        install,
        "Repository: required package or minimum version absent from the signed repository.\r\n",
    )?;
    check(b"pkg list\r", "pkg list\r\nbase 1.0.0\r\n")?;
    fs::rename(&published, &missing)?;
    fs::rename(&cyclic, &published)?;
    check(install, "Repository: package dependency cycle.\r\n")?;
    check(b"pkg list\r", "pkg list\r\nbase 1.0.0\r\n")?;

    fs::rename(&published, &cyclic)?;
    fs::rename(&valid, &published)?;
    let dependency = published.join("base-1.10.0.npkg");
    let bytes = fs::read(&dependency)?;
    let mut bad = bytes.clone();
    *bad.last_mut().ok_or("empty dependency fixture package")? ^= 1;
    fs::write(&dependency, bad)?;
    check(
        install,
        "Repository: package SHA-256 does not match the signed index.\r\n",
    )?;
    check(b"pkg list\r", "pkg list\r\nbase 1.0.0\r\n")?;
    fs::write(&dependency, bytes)?;
    if writable {
        check(b"pkg install extra-a.npkg\r", "Package installed.\r\n")?;
        check(b"pkg install extra-b.npkg\r", "Package installed.\r\n")?;
    }
    check(install, "Repository: installed app 1.0.0.\r\n")?;
    let installed = if writable {
        "base 1.10.0\r\nextra-a 1.0.0\r\nextra-b 1.0.0\r\napp 1.0.0\r\nhelper 1.0.0\r\n"
    } else {
        "base 1.10.0\r\napp 1.0.0\r\nhelper 1.0.0\r\n"
    };
    check(b"pkg list\r", installed)?;
    check(install, "Repository: app 1.0.0 already installed.\r\n")?;
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    if writable {
        return verify_vfs_registry(&image, &backing, installed, fixture.trusted_port, install);
    }
    check_package_commands(
        &image,
        &backing,
        "repository-dependencies-reboot",
        &[(
            b"pkg run app dependencies ready\r",
            "dependencies ready\r\nProgram exited.\r\n",
        )],
    )
}

fn verify_vfs_registry(
    disk: &Path,
    backing: &Path,
    installed: &str,
    port: u16,
    install: &[u8],
) -> Result<()> {
    if crate::vfs_disk::remove_binary(backing, "base-old.npkg").is_ok() {
        return Err("the VFS package backend released its rollback source".into());
    }
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, backing)?;
    let mut guest = Guest::start_configured(command, disk, "vfs-repository-reboot", false)?;
    guest.prompt(1)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    vfs_commands(
        &mut guest,
        &[
            (b"pkg list\r", installed),
            (
                b"pkg run app dependencies ready\r",
                "dependencies ready\r\nProgram exited.\r\n",
            ),
            (
                b"pkg remove base\r",
                "Package is required by another package.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    crate::vfs_disk::damage_package_snapshot(backing)?;
    let mut guest = open_repository_shell(disk, "vfs-repository-recovery", backing, port, true)?;
    vfs_commands(
        &mut guest,
        &[
            (
                b"pkg list\r",
                "base 1.0.0\r\nextra-a 1.0.0\r\nextra-b 1.0.0\r\n",
            ),
            (b"pkg run app\r", "Package not found.\r\n"),
            (install, "Repository: installed app 1.0.0.\r\n"),
            (b"pkg list\r", installed),
        ],
    )?;
    guest.send(b"exit\r")?;
    guest.prompt(4)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

pub fn test_keyboard(disk: &Path) -> Result<()> {
    let mut guest = Guest::start_with_io(disk, "keyboard", None, true)?;
    let screen = disk.with_extension("keyboard.ppm");
    guest.prompt(1)?;
    guest.keys(&[
        "v",
        "e",
        "r",
        "s",
        "i",
        "o",
        "shift-x",
        "backspace",
        "shift-y",
        "delete",
        "n",
        "ret",
    ])?;
    let trace = guest.prompt(2)?;
    if !trace.contains("nova> versioX\x08 \x08Y\x08 \x08n\r\nVersion: NovaOS ")
        || !trace.contains(" x86_64\r\nnova> ")
    {
        return Err(format!(
            "keyboard edit did not run version. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.capture(&screen)?;
    let captures = capture_scrollback(&mut guest, disk)?;
    guest.keys(&["r", "u", "n", "spc", "s", "h", "e", "l", "l", "ret"])?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    guest.keys(&["l", "s", "ret"])?;
    let trace = guest.prompt_text(SHELL_PROMPT, 2)?;
    if !trace.contains("nova$ ls\r\n") || !trace.contains("hello.elf\r\n") {
        return Err(format!(
            "keyboard did not reach the user shell. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.keys(&["e", "x", "i", "t", "ret"])?;
    guest.prompt(7)?;
    guest.keys(&["h", "a", "l", "t", "ret"])?;
    let trace = guest.exit(59)?;
    if !trace.contains("Shell closed.\r\nnova> halt\r\nHalting NovaOS.\r\n") {
        return Err("keyboard did not return to the boot console and halt".into());
    }

    let (width, height, pixels) = release::read_screen(&screen)?;
    if width < 320 || height < 200 {
        return Err("unexpected keyboard test screen size".into());
    }
    let scale = if width >= 640 && height >= 400 { 2 } else { 1 };
    let y = 16 + 3 * 9 * scale;
    // The response begins with V. Its first row lights columns zero and four.
    let pixel = |x, y| release::screen_pixel(width, &pixels, x, y);
    if pixel(16, y) != [0xed, 0xf4, 0xf8]
        || pixel(16 + scale, y) != [0x10, 0x18, 0x24]
        || pixel(16 + 4 * scale, y) != [0xed, 0xf4, 0xf8]
    {
        return Err(format!("version was not visible in {}", screen.display()).into());
    }
    verify_scrollback(&captures, width, height, &pixels)?;
    Ok(())
}

struct ScrollbackCaptures {
    live: PathBuf,
    older: PathBuf,
    after_end: PathBuf,
    after_down: PathBuf,
    after_typing: PathBuf,
}

fn capture_scrollback(guest: &mut Guest, disk: &Path) -> Result<ScrollbackCaptures> {
    let captures = ScrollbackCaptures {
        live: disk.with_extension("keyboard-live.ppm"),
        older: disk.with_extension("keyboard-history.ppm"),
        after_end: disk.with_extension("keyboard-after-end.ppm"),
        after_down: disk.with_extension("keyboard-after-down.ppm"),
        after_typing: disk.with_extension("keyboard-after-typing.ppm"),
    };
    for prompts in 3..=6 {
        guest.keys(&["h", "e", "l", "p", "ret"])?;
        guest.prompt(prompts)?;
    }
    // QEMU accepts sendkey before the guest has completed the redraw.
    // Observe the history label before sending a restoration key. Never
    // resend input or accept a partial frame as a successful transition.
    let live = scrollback_frame(guest, &captures.live, "live", |_, _, _| true)?;
    let history = |width: usize, height: usize, pixels: &[u8]| {
        let scale = if width >= 640 && height >= 400 { 2 } else { 1 };
        let rows = (height.saturating_sub(32) / (9 * scale)).min(MAX_VISIBLE_ROWS);
        let y = 16 + rows * 9 * scale;
        width > 16
            && height > y
            && release::screen_pixel(width, pixels, 16, y) == [0xad, 0xbe, 0xd2]
    };
    let restored = |_: usize, _: usize, pixels: &[u8]| pixels == live;
    guest.keys(&["pgup", "pgup", "pgup", "pgup"])?;
    scrollback_frame(guest, &captures.older, "history", history)?;
    guest.keys(&["end"])?;
    scrollback_frame(guest, &captures.after_end, "End", restored)?;
    let page = disk.with_extension("keyboard-page.ppm");
    guest.keys(&["pgup"])?;
    scrollback_frame(guest, &page, "before Page Down", history)?;
    guest.keys(&["pgdn"])?;
    scrollback_frame(guest, &captures.after_down, "Page Down", restored)?;
    guest.keys(&["pgup"])?;
    scrollback_frame(guest, &page, "before typing", history)?;
    guest.keys(&["x", "backspace"])?;
    scrollback_frame(guest, &captures.after_typing, "typing", restored)?;
    Ok(captures)
}

fn scrollback_frame(
    guest: &mut Guest,
    path: &Path,
    action: &str,
    matches: impl Fn(usize, usize, &[u8]) -> bool,
) -> Result<Vec<u8>> {
    let deadline = guest.deadline.min(Instant::now() + Duration::from_secs(2));
    loop {
        guest.capture(path)?;
        loop {
            thread::sleep(Duration::from_millis(20));
            if Instant::now() >= deadline || guest.child.try_wait()?.is_some() {
                return Err(format!(
                    "missing scrollback frame for {action} at {}",
                    path.display()
                )
                .into());
            }
            match release::read_screen(path) {
                Ok((width, height, pixels)) if matches(width, height, &pixels) => {
                    return Ok(pixels);
                }
                Ok(_) => break,
                Err(_) => continue, // The monitor may still be writing this dump.
            }
        }
    }
}

fn verify_scrollback(
    captures: &ScrollbackCaptures,
    width: usize,
    height: usize,
    initial: &[u8],
) -> Result<()> {
    let (older_width, older_height, older) = release::read_screen(&captures.older)?;
    let scale = if width >= 640 && height >= 400 { 2 } else { 1 };
    let first_lines = 3 * width * (16 + 4 * 9 * scale);
    let rows = ((height - 32) / (9 * scale)).min(MAX_VISIBLE_ROWS);
    if (older_width, older_height) != (width, height)
        || older[..first_lines] != initial[..first_lines]
        || release::screen_pixel(width, &older, 16, 16 + rows * 9 * scale) != [0xad, 0xbe, 0xd2]
    {
        return Err("Page Up did not show the earlier version output and history label".into());
    }

    let live = fs::read(&captures.live)?;
    for (path, action) in [
        (&captures.after_end, "End"),
        (&captures.after_down, "Page Down"),
        (&captures.after_typing, "typing"),
    ] {
        if fs::read(path)? != live {
            return Err(format!("{action} did not restore the live console").into());
        }
    }
    Ok(())
}

pub fn test_binary_storage(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("binary-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&backing)?
        .set_len(LEGACY_DISK_BYTES)?;
    write_test_sector(
        &backing,
        1,
        &nova_abi::storage::encode(1, b"legacy note").map_err(|_| "invalid test note")?,
    )?;

    let bytes: Vec<_> = (0..MAX_BINARY_BYTES).map(|index| index as u8).collect();
    let old = storage::store_binary(&backing, "echo.npkg", &bytes)?;
    let latest = storage::store_binary(&backing, "echo.npkg", &[0x81; 701])?;
    let verify = |guest: &mut Guest, info: nova_abi::storage::binary::BinaryInfo| -> Result<()> {
        guest.prompt(1)?;
        let trace = guest.command(b"binary echo.npkg\r", 1)?;
        if !trace.contains(&format!(
            "Binary echo.npkg: {} bytes, checksum {:08x}\r\n",
            info.bytes, info.checksum
        )) {
            return Err(format!("unexpected binary verification: {trace:?}").into());
        }
        Ok(())
    };

    let _launcher_lock = storage::lock_disk(&backing)?;
    if storage::store_binary(&backing, "echo.npkg", b"unexpected").is_ok() {
        return Err("importer did not respect the console disk lock".into());
    }
    let mut guest = Guest::start_with_storage(disk, "binary-latest", Some(&backing))?;
    verify(&mut guest, latest)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    // Corrupt the latest payload while keeping its catalog intact.
    let alternate = 47 + MAX_BINARY_BYTES.div_ceil(SECTOR_BYTES) as u32;
    write_test_sector(&backing, alternate + 1, &[0; SECTOR_BYTES])?;
    let mut guest = Guest::start_with_storage(disk, "binary-recovery", Some(&backing))?;
    verify(&mut guest, old)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let note = guest.command_at_prompt(SHELL_PROMPT, b"load\r", 1)?;
    if !note.contains("legacy note\r\n") {
        return Err("binary import did not preserve the legacy note".into());
    }
    guest.send(b"exit\r")?;
    guest.prompt(3)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    fs::remove_file(backing)?;
    Ok(())
}

pub fn test_disk_launch(disk: &Path, echo: &Path, fault: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("disk-app-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    let package = crate::package::encode(echo, "disk-echo", "1.0.0".parse()?)?;
    storage::store_binary(&backing, "echo.npkg", &package)?;
    storage::store_binary(&backing, "echo.elf", &fs::read(echo)?)?;
    storage::store_binary(&backing, "malformed.npkg", b"NOVA-PK1 invalid")?;
    storage::store_binary(&backing, "crash.elf", &fs::read(fault)?)?;

    let mut guest = open_storage_shell(disk, "disk-launch", &backing)?;
    let root = release::bootstrap_root(&guest.trace()?)?;
    let rejected: &[(&[u8], &str)] = &[
        (b"run echo.elf\r", "File not found.\r\n"),
        (b"run-disk absent.npkg\r", "File not found.\r\n"),
        (b"run-disk malformed.npkg\r", "Invalid executable.\r\n"),
        (b"run-disk ../echo.npkg\r", "Invalid file name.\r\n"),
    ];
    for (index, (command, expected)) in rejected.iter().enumerate() {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, index + 1)?;
        if !trace.ends_with(expected) || trace.contains("Task spawn:") {
            return Err(format!("unexpected disk launch rejection: {trace:?}").into());
        }
    }
    let mut first_frames = 0;
    for (index, (command, expected)) in [
        (
            b"run-disk echo.npkg disk package\r".as_slice(),
            "disk package\r\n",
        ),
        (b"run-disk echo.elf raw executable\r", "raw executable\r\n"),
        (
            b"run-disk crash.elf fail-writer\r",
            "Program faulted. Vector 0x0000000000000006\r\n",
        ),
        (b"run-disk echo.npkg after fault\r", "after fault\r\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, rejected.len() + index + 1)?;
        let id = index + 2;
        let trace = without_child_wait(&trace, id);
        if !trace.contains(&format!("\n{expected}")) && !trace.ends_with(expected) {
            return Err(format!("unexpected output from disk child: {trace:?}").into());
        }
        let frames: usize = serial_value(&trace, "Task 2 reclaim: ")?
            .rsplit_once(" frames=")
            .ok_or("missing disk task frame count")?
            .1
            .trim_end()
            .parse()?;
        verify_reclaimed_frames(&trace, 2, root, None, frames)?;
        if index == 0 {
            first_frames = frames;
        } else if index != 2
            && (frames != first_frames
                || !trace.contains(&format!(
                    "Task spawn: id={id} executable=disk reused={frames}"
                )))
        {
            return Err("disk launch did not reuse the previous executable frames".into());
        }
        let result = if index == 2 {
            expected
        } else {
            "Program exited.\r\n"
        };
        if !trace.ends_with(result) {
            return Err(format!("unexpected disk program completion: {trace:?}").into());
        }
    }
    halt_storage_shell(guest)?;
    fs::remove_file(backing)?;
    Ok(())
}

/// The frames of the large-BSS program's address space (ADR 0107): 14
/// listed ones (root, PDPT, 2 directories, 5 leaves, a data page, the stack
/// and 3 image pages: two of text, which crosses into a second leaf, and one
/// of read-only data) and its zero-filled tail: the data segment's 1024
/// pages beyond its file bytes and the leaf that holds only them.
const ZERO_FILLED_FRAMES: usize = 14 + 1024 + 1;

/// A program whose BSS passes the former 64-page image budget starts from
/// the data disk, finds its 1024 pages zero-filled and returns every frame.
pub fn test_zero_filled_data(disk: &Path, bss: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("disk-bss-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    storage::store_binary(&backing, "bss.elf", &fs::read(bss)?)?;
    let mut guest = open_storage_shell(disk, "disk-bss", &backing)?;
    let root = release::bootstrap_root(&guest.trace()?)?;
    let trace = guest.command_at_prompt(SHELL_PROMPT, b"run-disk bss.elf\r", 1)?;
    let trace = without_child_wait(&trace, 2);
    if !trace
        .contains("Zero-filled data: 1024 pages at 0x42000038 read zero and hold their values.\r\n")
        || !trace.ends_with("Program exited.\r\n")
    {
        return Err(format!("the large-BSS program failed: {trace:?}").into());
    }
    verify_reclaimed_frames(&trace, 2, root, None, ZERO_FILLED_FRAMES)?;
    halt_storage_shell(guest)?;
    fs::remove_file(backing)?;
    Ok(())
}

type PackageCommandCheck = (&'static [u8], &'static str);

fn check_package_commands(
    disk: &Path,
    backing: &Path,
    case: &str,
    commands: &[PackageCommandCheck],
) -> Result<()> {
    let mut guest = open_storage_shell(disk, case, backing)?;
    for (index, (command, expected)) in commands.iter().enumerate() {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, index + 1)?;
        let trace = without_child_wait(&trace, 2);
        if let Some(output) = expected.strip_suffix("Program exited.\r\n") {
            if !trace.contains(&format!("\n{output}")) || !trace.ends_with("Program exited.\r\n") {
                return Err(format!("{case} package launch: {trace:?}").into());
            }
        } else if !trace.ends_with(expected) || trace.contains("Task spawn:") {
            return Err(format!("{case} package response: {trace:?}").into());
        }
    }
    halt_storage_shell(guest)
}

fn verify_package_source_locked(disk: &Path, source: &str) -> Result<()> {
    match storage::store_binary(disk, source, b"would replace source") {
        Err(error) if error.to_string().contains("in use by an installed package") => Ok(()),
        result => Err(format!("package source {source} was not protected: {result:?}").into()),
    }
}

pub fn test_package_install(disk: &Path, echo: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("packages-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    let package = crate::package::encode(echo, "echo", "1.2.3".parse()?)?;
    crate::repository::test_and_stage(&backing, &package)?;
    storage::store_binary(&backing, "broken.npkg", b"invalid package")?;

    let commands: &[(&str, &[PackageCommandCheck])] = &[
        (
            "package-install",
            &[
                (b"pkg list\r", "No installed packages.\r\n"),
                (b"pkg install broken.npkg\r", "Invalid executable.\r\n"),
                (b"pkg install inbox.npkg\r", "Package installed.\r\n"),
                (
                    b"pkg install inbox.npkg\r",
                    "Package already installed.\r\n",
                ),
                (b"pkg list\r", "echo 1.2.3\r\n"),
            ],
        ),
        (
            "package-reboot",
            &[
                (b"pkg list\r", "echo 1.2.3\r\n"),
                (
                    b"pkg run echo persisted package\r",
                    "persisted package\r\nProgram exited.\r\n",
                ),
                (b"pkg remove echo\r", "Package removed.\r\n"),
                (b"pkg remove echo\r", "Package not found.\r\n"),
                (b"pkg list\r", "No installed packages.\r\n"),
            ],
        ),
        (
            "package-removed",
            &[
                (b"pkg list\r", "No installed packages.\r\n"),
                (b"pkg run echo\r", "Package not found.\r\n"),
                (
                    b"run-disk inbox.npkg source retained\r",
                    "source retained\r\nProgram exited.\r\n",
                ),
            ],
        ),
    ];
    for (case, commands) in commands {
        check_package_commands(disk, &backing, case, commands)?;
        if *case == "package-install" {
            verify_package_source_locked(&backing, "inbox.npkg")?;
        }
    }
    storage::store_binary(&backing, "inbox.npkg", &package)?;
    fs::remove_file(backing)?;
    Ok(())
}

pub fn test_package_update(disk: &Path, echo: &Path, ls: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("updates-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    for (source, elf, name, version) in [
        ("old.npkg", echo, "tool", "1.9.0"),
        ("new.npkg", ls, "tool", "1.10.0"),
        ("other.npkg", echo, "other", "9.0.0"),
    ] {
        let package = crate::package::encode(elf, name, version.parse()?)?;
        storage::store_binary(&backing, source, &package)?;
    }
    storage::store_binary(&backing, "broken.npkg", b"invalid package")?;

    check_package_commands(
        disk,
        &backing,
        "package-update",
        &[
            (b"pkg update new.npkg\r", "Package not found.\r\n"),
            (b"pkg install old.npkg\r", "Package installed.\r\n"),
            (b"pkg update other.npkg\r", "Package not found.\r\n"),
            (b"pkg update broken.npkg\r", "Invalid executable.\r\n"),
            (
                b"pkg update old.npkg\r",
                "Package version is not newer.\r\n",
            ),
            (b"pkg list\r", "tool 1.9.0\r\n"),
            (b"pkg update new.npkg\r", "Package updated.\r\n"),
            (
                b"pkg update old.npkg\r",
                "Package version is not newer.\r\n",
            ),
            (
                b"pkg update new.npkg\r",
                "Package version is not newer.\r\n",
            ),
            (b"write marker.txt live\r", "Written.\r\n"),
        ],
    )?;
    verify_package_source_locked(&backing, "new.npkg")?;
    verify_package_source_locked(&backing, "old.npkg")?;
    check_package_commands(
        disk,
        &backing,
        "package-updated-reboot",
        &[
            (b"pkg list\r", "tool 1.10.0\r\n"),
            (
                b"pkg run tool\r",
                "marker.txt 4 bytes\r\nProgram exited.\r\n",
            ),
        ],
    )?;

    // The install publishes slot zero and the update alone publishes slot one.
    write_test_sector(&backing, REGISTRY_SECTORS[1], &[0x5a; SECTOR_BYTES])?;
    check_package_commands(
        disk,
        &backing,
        "package-update-recovery",
        &[
            (b"pkg list\r", "tool 1.9.0\r\n"),
            (
                b"pkg run tool old executable\r",
                "old executable\r\nProgram exited.\r\n",
            ),
        ],
    )?;
    fs::remove_file(backing)?;
    Ok(())
}

pub fn test_package_dependencies(disk: &Path, echo: &Path) -> Result<()> {
    use nova_abi::package::{Dependencies, Dependency};

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = disk.with_extension(format!("dependencies-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&path);
    let backing = storage::prepare(&path)?;
    for (source, name, version, required) in [
        ("base-old.npkg", "base", "1.0.0", None),
        ("base-new.npkg", "base", "1.1.0", None),
        ("app.npkg", "app", "1.0.0", Some(("base", "1.1.0"))),
        ("cycle.npkg", "base", "2.0.0", Some(("app", "1.0.0"))),
    ] {
        let dependencies = match required {
            Some((dependency, minimum)) => {
                Dependencies::new(name, [Dependency::new(dependency, minimum.parse()?)?])?
            }
            None => Dependencies::default(),
        };
        let package =
            crate::package::encode_with_dependencies(echo, name, version.parse()?, dependencies)?;
        storage::store_binary(&backing, source, &package)?;
    }

    check_package_commands(
        disk,
        &backing,
        "package-dependencies",
        &[
            (
                b"run-disk app.npkg\r",
                "Package dependency missing or too old.\r\n",
            ),
            (
                b"pkg install app.npkg\r",
                "Package dependency missing or too old.\r\n",
            ),
            (b"pkg install base-old.npkg\r", "Package installed.\r\n"),
            (
                b"pkg install app.npkg\r",
                "Package dependency missing or too old.\r\n",
            ),
            (b"pkg update base-new.npkg\r", "Package updated.\r\n"),
            (b"pkg install app.npkg\r", "Package installed.\r\n"),
            (b"pkg update cycle.npkg\r", "Package dependency cycle.\r\n"),
            (
                b"pkg remove base\r",
                "Package is required by another package.\r\n",
            ),
            (b"pkg list\r", "base 1.1.0\r\napp 1.0.0\r\n"),
        ],
    )?;
    check_package_commands(
        disk,
        &backing,
        "package-dependencies-reboot",
        &[
            (b"pkg list\r", "base 1.1.0\r\napp 1.0.0\r\n"),
            (
                b"pkg run app dependencies ready\r",
                "dependencies ready\r\nProgram exited.\r\n",
            ),
            (
                b"pkg remove base\r",
                "Package is required by another package.\r\n",
            ),
            (b"pkg remove app\r", "Package removed.\r\n"),
            (b"pkg remove base\r", "Package removed.\r\n"),
            (b"pkg list\r", "No installed packages.\r\n"),
        ],
    )?;
    fs::remove_file(backing)?;
    Ok(())
}

pub fn test_vfs(disk: &Path, app_bytes: u64) -> Result<()> {
    let mut guest = Guest::start(disk, "vfs-boot-mount")?;
    guest.prompt(1)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    let size = format!("{app_bytes} bytes\r\n");
    let requests = [
        (b"run fs.elf vfs-ls /\r".as_slice(), "boot\r\n", true),
        (
            b"run fs.elf vfs-ls /boot\r",
            "shell.elf\r\nhello.elf\r\nfs.elf\r\n",
            true,
        ),
        (b"run fs.elf vfs-size /boot/fs.elf\r", &size, true),
        (
            b"run fs.elf vfs-size /boot/../fs.elf\r",
            "VFS operation failed: InvalidPath\r\n",
            false,
        ),
        (
            b"run fs.elf vfs-size /boot\r",
            "VFS operation failed: IsDirectory\r\n",
            false,
        ),
        (
            b"run fs.elf vfs-size /boot/missing\r",
            "VFS operation failed: NotFound\r\n",
            false,
        ),
        (b"run fs.elf vfs-size /boot/fs.elf\r", &size, true),
    ];
    for (index, (input, expected, success)) in requests.into_iter().enumerate() {
        let trace = guest.command_at_prompt(SHELL_PROMPT, input, index + 1)?;
        let trace = without_child_wait(&trace, index + 2);
        let completion = if success {
            "Program exited.\r\n"
        } else {
            "Program returned an error. Status 0x0000000000000001\r\n"
        };
        if !trace.contains(&format!("\n{expected}")) || !trace.ends_with(completion) {
            return Err(format!("unexpected VFS response. See {}", guest.log.display()).into());
        }
    }
    halt_storage_shell(guest)
}

pub fn test_vfs_data(disk: &Path, app_bytes: u64) -> Result<()> {
    use nova_abi::storage::data::HEADER_SECTORS;

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("vfs-data-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    let legacy_path = disk.with_extension(format!("vfs-legacy-{nonce}.img"));
    let _legacy_scratch = Scratch::new(&legacy_path);
    let legacy = storage::prepare(&legacy_path)?;
    crate::vfs_disk::create(&backing, crate::vfs_disk::Format::Raw)?;
    let mut guest = start_data_shell(disk, "vfs-data-write", &legacy, &backing, false)?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-ls /\r", "boot\r\ndata\r\n"),
            (b"save legacy on second controller\r", "Saved.\r\n"),
            (
                b"run fs.elf vfs-mkdir /data/a\r",
                "VFS operation failed: Denied\r\n",
            ),
            (
                b"run-write fs.elf vfs-rm /data/system/registry\r",
                "VFS operation failed: Denied\r\n",
            ),
            (
                b"run-write fs.elf vfs-mkdir /data/a\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run-write fs.elf vfs-mkdir /data/a/b\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run-write fs.elf vfs-cp /boot/fs.elf /data/a/b/x\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run-write fs.elf vfs-rm /data/a\r",
                "VFS operation failed: NotEmpty\r\n",
            ),
            (
                b"run-write fs.elf vfs-mv /data/a/b/x /boot/x\r",
                "VFS operation failed: CrossMount\r\n",
            ),
            (
                b"run-write fs.elf vfs-mv /data/a/b/x /data/a/x\r",
                "VFS operation completed.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    let exact = format!("Matched {app_bytes} bytes.\r\n");
    let mut guest = start_data_shell(disk, "vfs-data-reboot", &legacy, &backing, false)?;
    vfs_commands(
        &mut guest,
        &[
            (b"load\r", "legacy on second controller\r\n"),
            (b"run fs.elf vfs-cmp /boot/fs.elf /data/a/x\r", &exact),
            (
                b"run fs.elf vfs-size /data/a/b/x\r",
                "VFS operation failed: NotFound\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    let mut guest = start_data_shell(disk, "vfs-data-ata-reboot", &legacy, &backing, true)?;
    vfs_commands(
        &mut guest,
        &[(b"run fs.elf vfs-cmp /boot/fs.elf /data/a/x\r", &exact)],
    )?;
    halt_storage_shell(guest)?;

    let mut file = fs::File::open(&backing)?;
    let mut newest = (0, 0);
    for sector in HEADER_SECTORS {
        file.seek(SeekFrom::Start(u64::from(sector) * SECTOR_BYTES as u64 + 8))?;
        let mut generation = [0; 8];
        file.read_exact(&mut generation)?;
        newest = newest.max((u64::from_le_bytes(generation), sector));
    }
    drop(file);
    write_test_sector(&backing, newest.1, &[0; SECTOR_BYTES])?;
    let mut guest = start_data_shell(disk, "vfs-data-recovery", &legacy, &backing, false)?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-cmp /boot/fs.elf /data/a/b/x\r", &exact),
            (
                b"run fs.elf vfs-size /data/a/x\r",
                "VFS operation failed: NotFound\r\n",
            ),
            (
                b"run-write fs.elf vfs-rm /data/a/b/x\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run-write fs.elf vfs-rm /data/a/b\r",
                "VFS operation completed.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;
    fs::remove_file(backing)?;
    fs::remove_file(legacy)?;
    Ok(())
}

/// Bytes of the large file of the version-2 guests: beyond version 1's
/// 504 KiB files.
const V2_FILE_BYTES: usize = 600 * 1024;
/// Files in one directory: beyond version 1's 64 catalog records.
const V2_FILES: usize = 100;

/// Mount a version-2 volume migrated from version 1 in the kernel, use it
/// beyond version 1's limits, reboot over Virtio-blk and ATA, check it on
/// the host, and recover the previous generation after damage.
pub fn test_volume_v2(disk: &Path) -> Result<()> {
    use crate::vfs_disk::{self, Format};
    use nova_abi::storage::{data_volume::DataVolume, v2};

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let v1 = disk.with_extension(format!("vfs-v1-{nonce}.img"));
    let _v1_scratch = Scratch::new(&v1);
    let backing = disk.with_extension(format!("vfs-v2-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    let legacy_path = disk.with_extension(format!("vfs-v2-legacy-{nonce}.img"));
    let _legacy_scratch = Scratch::new(&legacy_path);
    let legacy = storage::prepare(&legacy_path)?;
    // A version-1 volume with a file, migrated to 64 MiB.
    vfs_disk::create(&v1, Format::Raw)?;
    let mut guest = start_data_shell(disk, "volume-v1-source", &legacy, &v1, false)?;
    vfs_commands(
        &mut guest,
        &[(
            b"run-write fs.elf vfs-fill /data/kept 5000\r",
            "VFS operation completed.\r\n",
        )],
    )?;
    halt_storage_shell(guest)?;
    vfs_disk::migrate(&v1, &backing, Format::Raw, vfs_disk::V2_BYTES)?;
    let sectors = vfs_disk::V2_BYTES / SECTOR_BYTES as u64;
    let transport = format!("{sectors} sectors, flush enabled.");
    let format_line = format!("VFS volume: format 2, sectors 0-{}.", sectors - 1);

    let mut guest = start_v2_shell(disk, "volume-v2-write", &legacy, &backing, Some(&transport))?;
    check_v2_mount(&guest, &format_line)?;
    let big = format!("run-write fs.elf vfs-fill /data/big {V2_FILE_BYTES}\r");
    let many = format!("run-write fs.elf vfs-many /data/many {V2_FILES}\r");
    let count = format!("{V2_FILES} entries\r\n");
    let checked = format!("Checked {V2_FILE_BYTES} bytes.\r\n");
    let check_big = format!("run fs.elf vfs-check /data/big {V2_FILE_BYTES}\r");
    vfs_commands(
        &mut guest,
        &[
            (
                b"run fs.elf vfs-check /data/kept 5000\r",
                "Checked 5000 bytes.\r\n",
            ),
            (
                b"run-write fs.elf vfs-mkdir /data/many\r",
                "VFS operation completed.\r\n",
            ),
            (many.as_bytes(), "VFS operation completed.\r\n"),
            (b"run fs.elf vfs-count /data/many\r", &count),
            (big.as_bytes(), "VFS operation completed.\r\n"),
            (check_big.as_bytes(), &checked),
        ],
    )?;
    halt_storage_shell(guest)?;

    let mut guest = start_v2_shell(disk, "volume-v2-ata", &legacy, &backing, None)?;
    check_v2_mount(&guest, &format_line)?;
    vfs_commands(
        &mut guest,
        &[
            (check_big.as_bytes(), &checked),
            (b"run fs.elf vfs-count /data/many\r", &count),
            (
                b"run-write fs.elf vfs-rm /data/big\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run fs.elf vfs-size /data/big\r",
                "VFS operation failed: NotFound\r\n",
            ),
            // One transaction, the last.
            (
                b"run-write fs.elf vfs-mkdir /data/last\r",
                "VFS operation completed.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    // The host checks the whole volume, then damages the newest superblock.
    let generation = {
        let mut volume = vfs_disk::open(&backing)?;
        let DataVolume::V2(volume) = &mut volume else {
            return Err("the migrated volume is not version 2".into());
        };
        let stats = volume
            .check(|_, _| {})
            .map_err(|error| format!("the guest left an invalid volume: {error:?}"))?;
        // The kept file, the registry and the many files; the root, the
        // system, sources, many and last directories.
        if stats.files != V2_FILES as u64 + 2 || stats.directories != 5 || stats.orphans != 0 {
            return Err(format!("unexpected volume contents: {stats:?}").into());
        }
        volume.generation()
    };
    let mut file = fs::File::open(&backing)?;
    let mut newest = (0, 0);
    for slot in [1_u64, 2] {
        file.seek(SeekFrom::Start(slot * v2::BLOCK_BYTES as u64 + 8))?;
        let mut bytes = [0; 8];
        file.read_exact(&mut bytes)?;
        newest = newest.max((u64::from_le_bytes(bytes), slot));
    }
    drop(file);
    if newest.0 != generation {
        return Err("the newest superblock is not the checked generation".into());
    }
    write_test_sector(&backing, (newest.1 * 8) as u32, &[0; SECTOR_BYTES])?;
    let mut guest = start_v2_shell(
        disk,
        "volume-v2-recovery",
        &legacy,
        &backing,
        Some(&transport),
    )?;
    check_v2_mount(&guest, &format_line)?;
    // The previous generation precedes the last directory, which is then
    // created again; the other files are intact.
    vfs_commands(
        &mut guest,
        &[
            (
                b"run fs.elf vfs-count /data/last\r",
                "VFS operation failed: NotFound\r\n",
            ),
            (
                b"run fs.elf vfs-check /data/kept 5000\r",
                "Checked 5000 bytes.\r\n",
            ),
            (b"run fs.elf vfs-count /data/many\r", &count),
            (
                b"run-write fs.elf vfs-mkdir /data/last\r",
                "VFS operation completed.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;
    let mut volume = vfs_disk::open(&backing)?;
    let DataVolume::V2(volume) = &mut volume else {
        return Err("the recovered volume is not version 2".into());
    };
    let stats = volume
        .check(|_, _| {})
        .map_err(|error| format!("the recovered volume is invalid: {error:?}"))?;
    if stats.directories != 5 || volume.generation() != generation {
        return Err(format!("unexpected recovered volume: {stats:?}").into());
    }
    println!(
        "Volume v2: {V2_FILES} files in one directory and a {V2_FILE_BYTES}-byte file over Virtio-blk and ATA; recovered generation {} after damage to {generation}.",
        generation - 1
    );
    Ok(())
}

fn start_v2_shell(
    disk: &Path,
    case: &str,
    legacy: &Path,
    backing: &Path,
    virtio: Option<&str>,
) -> Result<Guest> {
    let mut command = qemu(disk, 128)?;
    storage::attach(&mut command, legacy)?;
    if virtio.is_some() {
        storage::attach_vfs(&mut command, backing)?;
    } else {
        storage::attach_vfs_ata(&mut command, backing)?;
    }
    start_vfs_shell(disk, case, command, virtio)
}

fn check_v2_mount(guest: &Guest, line: &str) -> Result<()> {
    let log = fs::read_to_string(&guest.log)?;
    if !log.lines().any(|candidate| candidate == line) {
        return Err(format!("missing {line:?}. See {}", guest.log.display()).into());
    }
    Ok(())
}

pub fn test_gpt(disk: &Path, app_bytes: u64, echo: &Path) -> Result<()> {
    use crate::vfs_disk::{self, GPT_SECTORS, GPT_START};
    use nova_abi::storage::{
        block::{BlockDevice, Extent},
        gpt::{self, DATA_TYPE, Partition},
        media::VOLUME_SECTORS,
    };

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("gpt-data-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create(&backing, vfs_disk::Format::Gpt)?;
    let last = GPT_START + VOLUME_SECTORS - 1;
    // Add two neighboring partitions to this closed test image and seed their
    // sectors nearest to the volume. The volume's own bytes remain in place.
    let mut device = storage::DiskFile(
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&backing)?,
    );
    let entries = [
        Partition {
            kind: [1; 16],
            id: [2; 16],
            extent: Extent::new(1024, GPT_START - 1, GPT_SECTORS).unwrap(),
        },
        Partition {
            kind: DATA_TYPE,
            id: [3; 16],
            extent: Extent::new(GPT_START, last, GPT_SECTORS).unwrap(),
        },
        Partition {
            kind: [1; 16],
            id: [4; 16],
            extent: Extent::new(last + 1, last + 128, GPT_SECTORS).unwrap(),
        },
    ];
    gpt::format(&mut device, GPT_SECTORS, [5; 16], &entries)
        .map_err(|error| format!("GPT fixture: {error:?}"))?;
    device
        .write(GPT_START - 1, &[0x33; SECTOR_BYTES])
        .map_err(|error| format!("{error:?}"))?;
    device
        .write(last + 1, &[0x55; SECTOR_BYTES])
        .map_err(|error| format!("{error:?}"))?;
    drop(device);

    let package = crate::package::encode(echo, "gpt-app", "1.0.0".parse()?)?;
    storage::store_binary(&backing, "gpt.npkg", &package)?;
    let before = fs::read(&backing)?;
    let partition = GPT_START as usize * SECTOR_BYTES..(last as usize + 1) * SECTOR_BYTES;
    let unchanged_outside = |snapshot: &[u8]| -> Result<()> {
        let after = fs::read(&backing)?;
        if snapshot[..partition.start] != after[..partition.start]
            || snapshot[partition.end..] != after[partition.end..]
        {
            return Err("GPT metadata or a neighboring partition changed".into());
        }
        Ok(())
    };

    let expected = format!("VFS volume: GPT LBAs {GPT_START}-{last} (both tables).");
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = start_gpt_shell(disk, "gpt-write", command, &expected, true)?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-ls /\r", "boot\r\ndata\r\n"),
            (
                b"run-write fs.elf vfs-mkdir /data/gpt\r",
                "VFS operation completed.\r\n",
            ),
            (
                b"run-write fs.elf vfs-cp /boot/fs.elf /data/gpt/fs\r",
                "VFS operation completed.\r\n",
            ),
            (b"pkg install gpt.npkg\r", "Package installed.\r\n"),
        ],
    )?;
    halt_storage_shell(guest)?;
    unchanged_outside(&before)?;

    let exact = format!("Matched {app_bytes} bytes.\r\n");
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = start_gpt_shell(disk, "gpt-reboot", command, &expected, true)?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-cmp /boot/fs.elf /data/gpt/fs\r", &exact),
            (
                b"pkg run gpt-app gpt package persisted\r",
                "gpt package persisted\r\nProgram exited.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    write_test_sector(&backing, 1, &[0; SECTOR_BYTES])?;
    let degraded = fs::read(&backing)?;
    let expected = format!("VFS volume: GPT LBAs {GPT_START}-{last} (backup table).");
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs_ata(&mut command, &backing)?;
    let mut guest = start_gpt_shell(disk, "gpt-backup-ata", command, &expected, false)?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-cmp /boot/fs.elf /data/gpt/fs\r", &exact),
            (
                b"run-write fs.elf vfs-mkdir /data/gpt/backup\r",
                "VFS operation completed.\r\n",
            ),
            (b"pkg list\r", "gpt-app 1.0.0\r\n"),
        ],
    )?;
    halt_storage_shell(guest)?;
    unchanged_outside(&degraded)?;

    let mut invalid = fs::read(&backing)?;
    invalid[SECTOR_BYTES..2 * SECTOR_BYTES]
        .copy_from_slice(&before[SECTOR_BYTES..2 * SECTOR_BYTES]);
    let disk_last = GPT_SECTORS as usize - 1;
    for (header, entries) in [(1, 2), (disk_last, disk_last - 32)] {
        let array = &mut invalid[entries * SECTOR_BYTES..(entries + 32) * SECTOR_BYTES];
        // The CRCs will validate, but the data partition now overlaps its successor.
        array[128 + 40..128 + 48].copy_from_slice(&(last + 1).to_le_bytes());
        let checksum = gpt::crc32(array);
        let header = &mut invalid[header * SECTOR_BYTES..(header + 1) * SECTOR_BYTES];
        header[88..92].copy_from_slice(&checksum.to_le_bytes());
        header[16..20].fill(0);
        let checksum = gpt::crc32(&header[..92]);
        header[16..20].copy_from_slice(&checksum.to_le_bytes());
    }
    fs::write(&backing, &invalid)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = start_gpt_shell(
        disk,
        "gpt-rejected",
        command,
        "VFS volume rejected: Gpt(NoValidCopy).",
        true,
    )?;
    vfs_commands(
        &mut guest,
        &[
            (
                b"run-write fs.elf vfs-mkdir /data/rejected\r",
                "VFS operation failed: InvalidDisk\r\n",
            ),
            (b"pkg list\r", "Invalid data disk or record.\r\n"),
        ],
    )?;
    halt_storage_shell(guest)?;
    if fs::read(&backing)? != invalid {
        return Err("guest changed a rejected GPT image".into());
    }
    fs::remove_file(backing)?;
    Ok(())
}

fn start_gpt_shell(
    disk: &Path,
    case: &str,
    command: Command,
    expected: &str,
    virtio: bool,
) -> Result<Guest> {
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    let boot = guest.prompt(1)?;
    let capacity = crate::vfs_disk::GPT_SECTORS;
    let has_virtio = boot.lines().any(|line| {
        line.starts_with("VFS disk: Virtio-blk PCI ")
            && line.ends_with(&format!("{capacity} sectors, flush enabled."))
    });
    if !boot.lines().any(|line| line == expected) || virtio != has_virtio {
        return Err(format!(
            "expected GPT mount result {expected:?}. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    Ok(guest)
}

fn start_data_shell(
    disk: &Path,
    case: &str,
    legacy: &Path,
    backing: &Path,
    ata: bool,
) -> Result<Guest> {
    let mut command = qemu(disk, 128)?;
    storage::attach(&mut command, legacy)?;
    if ata {
        storage::attach_vfs_ata(&mut command, backing)?;
    } else {
        storage::attach_vfs(&mut command, backing)?;
    }
    start_vfs_shell(
        disk,
        case,
        command,
        (!ata).then_some("32768 sectors, flush enabled."),
    )
}

pub fn test_package_reclamation(disk: &Path, echo: &Path) -> Result<()> {
    use crate::vfs_disk::{V2_BYTES, Version};
    reclamation(disk, echo, Version::V1)?;
    reclamation(disk, echo, Version::V2(V2_BYTES))
}

/// The data blocks that a full check of a version-2 volume finds.
fn v2_data_blocks(volume: &mut crate::vfs_disk::HostVolume) -> Result<u64> {
    let nova_abi::storage::data_volume::DataVolume::V2(volume) = volume else {
        return Err("expected a version-2 volume".into());
    };
    let stats = volume
        .check(|_, _| {})
        .map_err(|error| format!("invalid version-2 volume: {error:?}"))?;
    Ok(stats.data_blocks)
}

fn reclamation(disk: &Path, echo: &Path, version: crate::vfs_disk::Version) -> Result<()> {
    use crate::vfs_disk::Version;
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("reclaim-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    crate::vfs_disk::create_version(&backing, crate::vfs_disk::Format::Raw, version)?;
    let (transport, suffix) = match version {
        Version::V1 => ("32768 sectors, flush enabled.".to_string(), ""),
        Version::V2(bytes) => (
            format!("{} sectors, flush enabled.", bytes / SECTOR_BYTES as u64),
            "-v2",
        ),
    };
    let mut sizes = [0; 3];
    for ((source, version), size) in [
        ("old.npkg", "1.0.0"),
        ("current.npkg", "2.0.0"),
        ("next.npkg", "3.0.0"),
    ]
    .into_iter()
    .zip(&mut sizes)
    {
        let package = crate::package::encode(echo, "reclaim", version.parse()?)?;
        *size = package.len();
        storage::store_binary(&backing, source, &package)?;
    }
    let [old_bytes, current_bytes, _] = sizes;
    storage::store_binary(&backing, "spare.elf", &fs::read(echo)?)?;
    let mut before = crate::vfs_disk::open(&backing)?;
    let (blocks, nodes) = (before.free_blocks(), before.free_nodes());
    let data_before = match version {
        Version::V1 => 0,
        Version::V2(_) => v2_data_blocks(&mut before)?,
    };
    drop(before);
    let old_size = format!("{old_bytes} bytes\r\n");
    let retained_size = format!("{current_bytes} bytes\r\n");

    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = start_vfs_shell(
        disk,
        &format!("reclaim-live{suffix}"),
        command,
        Some(&transport),
    )?;
    vfs_commands(
        &mut guest,
        &[
            (b"pkg install old.npkg\r", "Package installed.\r\n"),
            (b"pkg update current.npkg\r", "Package updated.\r\n"),
            (
                b"run fs.elf vfs-size /data/system/sources/old.npkg\r",
                &old_size,
            ),
            (b"pkg update next.npkg\r", "Package updated.\r\n"),
            (
                b"run fs.elf vfs-size /data/system/sources/old.npkg\r",
                "VFS operation failed: NotFound\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;

    let mut after = crate::vfs_disk::open(&backing)?;
    match version {
        Version::V1 => {
            let expected_blocks =
                nova_abi::storage::data::Volume::<storage::DiskFile>::blocks_for_file(old_bytes);
            if after.free_blocks() != blocks + expected_blocks || after.free_nodes() != nodes + 1 {
                return Err("unexpected free capacity after package reclamation".into());
            }
            println!("Package reclamation: {expected_blocks} blocks, 1 inode.");
        }
        Version::V2(_) => {
            // Every source was stored before the guest ran; it reclaimed old.
            let expected = data_before - old_bytes.div_ceil(4096) as u64;
            let data_after = v2_data_blocks(&mut after)?;
            if data_after != expected {
                return Err(format!(
                    "version-2 data blocks after reclamation: {data_after}, expected {expected}"
                )
                .into());
            }
            println!(
                "Package reclamation on version 2: {data_before} to {data_after} data blocks."
            );
        }
    }
    drop(after);

    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = start_vfs_shell(
        disk,
        &format!("reclaim-reboot{suffix}"),
        command,
        Some(&transport),
    )?;
    let spare_size = format!("{} bytes\r\n", fs::metadata(echo)?.len());
    vfs_commands(
        &mut guest,
        &[
            (
                b"run fs.elf vfs-size /data/system/sources/old.npkg\r",
                "VFS operation failed: NotFound\r\n",
            ),
            (
                b"run fs.elf vfs-size /data/system/sources/current.npkg\r",
                &retained_size,
            ),
            (
                b"run fs.elf vfs-size /data/system/sources/spare.elf\r",
                &spare_size,
            ),
            (b"pkg list\r", "reclaim 3.0.0\r\n"),
            (
                b"pkg run reclaim package preserved\r",
                "package preserved\r\nProgram exited.\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)
}

pub fn test_block_cache(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("block-cache-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    crate::vfs_disk::create(&backing, crate::vfs_disk::Format::Gpt)?;
    let original = fs::read(&backing)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "block-cache", false)?;
    let boot = guest.prompt(1)?;
    serial_value(&boot, "VFS disk: Virtio-blk PCI ")?;
    expect_ordered_lines(&boot, &["VFS volume: GPT LBAs 2048-34815 (both tables)."])?;
    let baseline = block_cache_stats(&mut guest, 1)?;
    let mut samples = [Stats::default(); 2];
    for (pass, sample) in samples.iter_mut().enumerate() {
        guest.send(b"run shell\r")?;
        let prompt = 2 * pass + 1;
        guest.prompt_text(SHELL_PROMPT, prompt)?;
        let result = guest.command_at_prompt(
            SHELL_PROMPT,
            b"run fs.elf vfs-size /data/system/registry\r",
            prompt,
        )?;
        if !vfs_response(&result)
            .lines()
            .any(|line| line == "4096 bytes")
        {
            return Err(format!("registry size missing. See {}", guest.log.display()).into());
        }
        guest.send(b"exit\r")?;
        let prompt = 2 * pass + 3;
        guest.prompt(prompt)?;
        *sample = block_cache_stats(&mut guest, prompt)?;
    }
    let [cold, warm] = samples;
    if baseline != Stats::default()
        || cold.misses == 0
        || warm.misses != cold.misses
        || warm.hits <= cold.hits
        || warm.writes != 0
        || warm.errors != 0
    {
        return Err(format!(
            "unexpected block cache counters {baseline:?}, {cold:?}, {warm:?}. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    if fs::read(&backing)? != original {
        return Err("block cache read scenario changed its backing image".into());
    }
    Ok(())
}

fn block_cache_stats(guest: &mut Guest, prompt: usize) -> Result<Stats> {
    let response = guest.command(b"block-cache\r", prompt)?;
    let mut fields = serial_value(&response, "Block cache: ")?.split_ascii_whitespace();
    let mut counter = |prefix| -> Result<u64> {
        Ok(fields
            .next()
            .and_then(|field| field.strip_prefix(prefix))
            .ok_or("missing block cache counter")?
            .parse()?)
    };
    Ok(Stats {
        hits: counter("hits=")?,
        misses: counter("misses=")?,
        writes: counter("writes=")?,
        errors: counter("errors=")?,
    })
}

pub fn test_virtio_blk_errors(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let backing = disk.with_extension(format!("virtio-blk-errors-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    let config = backing.with_extension("conf");
    let _config_scratch = Scratch::new(&config);
    crate::vfs_disk::create(&backing, crate::vfs_disk::Format::Raw)?;
    fs::write(
        &config,
        b"\
[set-state]\n\
event = \"write_aio\"\n\
state = \"1\"\n\
new_state = \"2\"\n\
\n\
[inject-error]\n\
event = \"flush_to_disk\"\n\
iotype = \"flush\"\n\
state = \"2\"\n\
errno = \"5\"\n\
once = \"on\"\n",
    )?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs_fault(&mut command, &backing, &config)?;
    let mut guest = start_vfs_shell(
        disk,
        "virtio-blk-flush-error",
        command,
        Some("32768 sectors, flush enabled."),
    )?;
    vfs_commands(
        &mut guest,
        &[
            (
                b"run-write fs.elf vfs-mkdir /data/retry\r",
                "VFS operation failed: Device\r\n",
            ),
            (
                b"run fs.elf vfs-ls /data/retry\r",
                "VFS operation failed: NotFound\r\n",
            ),
            (
                b"run-write fs.elf vfs-mkdir /data/retry\r",
                "VFS operation completed.\r\n",
            ),
        ],
    )?;
    guest.send(b"exit\r")?;
    guest.prompt(2)?;
    let stats = block_cache_stats(&mut guest, 2)?;
    if stats.errors != 1 || stats.writes <= stats.errors {
        return Err(format!(
            "flush failure or retry uncounted. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    let before = fs::read(&backing)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_readonly_vfs(&mut command, &backing)?;
    let mut guest = start_vfs_shell(
        disk,
        "virtio-blk-read-only",
        command,
        Some("32768 sectors, read-only."),
    )?;
    vfs_commands(
        &mut guest,
        &[
            (b"run fs.elf vfs-ls /data\r", "system\r\nretry\r\n"),
            (
                b"run-write fs.elf vfs-mkdir /data/refused\r",
                "VFS operation failed: Device\r\n",
            ),
        ],
    )?;
    halt_storage_shell(guest)?;
    if fs::read(&backing)? != before {
        return Err("read-only Virtio guest changed its backing image".into());
    }
    fs::remove_file(config)?;
    fs::remove_file(backing)?;
    Ok(())
}

fn start_vfs_shell(
    disk: &Path,
    case: &str,
    command: Command,
    virtio_mode: Option<&str>,
) -> Result<Guest> {
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    let boot = guest.prompt(1)?;
    let marker = boot
        .lines()
        .find(|line| line.starts_with("VFS disk: Virtio-blk PCI "));
    match (virtio_mode, marker) {
        (Some(mode), Some(line)) if line.ends_with(mode) => {}
        (None, None) => {}
        _ => {
            return Err(format!(
                "unexpected writable-volume transport. See {}",
                guest.log.display()
            )
            .into());
        }
    }
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    Ok(guest)
}

fn vfs_commands(guest: &mut Guest, cases: &[(&[u8], &str)]) -> Result<()> {
    for (index, &(command, marker)) in cases.iter().enumerate() {
        let trace = guest.command_at_prompt(SHELL_PROMPT, command, index + 1)?;
        let trace = vfs_response(&trace);
        let matched = if let Some(output) = marker.strip_suffix("Program exited.\r\n") {
            trace.contains(&format!("\r\n{output}")) && trace.ends_with("Program exited.")
        } else {
            trace.contains(marker.trim_end())
        };
        if !matched {
            return Err(
                format!("missing VFS marker {marker:?}. See {}", guest.log.display()).into(),
            );
        }
    }
    Ok(())
}

fn repository_launch_ok(trace: &str) -> bool {
    let output = without_spawn_wait(trace);
    output.contains("\nguest repository\r\n") && output.ends_with("Program exited.\r\n")
}

fn without_spawn_wait(trace: &str) -> String {
    let caller = trace.lines().find_map(|line| {
        line.strip_prefix("Task spawn: id=")?
            .split_ascii_whitespace()
            .next()?
            .parse()
            .ok()
    });
    // A timer can deliver the parent's wait log between any two bytes
    // printed by the child, including inside a line of application output.
    match caller {
        Some(id) => without_child_wait(trace, id),
        None => trace.to_owned(),
    }
}

fn vfs_response(trace: &str) -> String {
    without_spawn_wait(trace)
        .lines()
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn test_storage_acceptance(disk: &Path) -> Result<()> {
    const PATCH_OFFSET: usize = 1535;
    const PATCH: &str = "NEW";

    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let data_path = disk.with_extension(format!("acceptance-{}-{nonce}.img", std::process::id()));
    let _scratch = Scratch::new(&data_path);
    let backing = storage::prepare(&data_path)?;
    let mut writer = open_storage_shell(disk, "storage-app-save", &backing)?;
    let saved = writer.command_at_prompt(
        SHELL_PROMPT,
        b"run-write storage-writer.elf save-max-file archive.txt\r",
        1,
    )?;
    verify_writer(&saved, 2, "Full file saved and size limit verified.")?;
    let patch_command =
        format!("run-write storage-writer.elf patch archive.txt {PATCH_OFFSET} {PATCH}\r");
    let patched = writer.command_at_prompt(SHELL_PROMPT, patch_command.as_bytes(), 2)?;
    verify_writer(&patched, 3, "Patched.")?;
    halt_storage_shell(writer)?;

    let mut original = String::with_capacity(MAX_SAVED_FILE_TEXT);
    for index in 0..MAX_SAVED_FILE_TEXT / MAX_FILE_WRITE_CHUNK {
        original.extend(std::iter::repeat_n(
            char::from(b'A' + index as u8),
            MAX_FILE_WRITE_CHUNK,
        ));
    }
    let mut updated = original.clone();
    updated.replace_range(PATCH_OFFSET..PATCH_OFFSET + PATCH.len(), PATCH);
    let mut reader = open_storage_shell(disk, "storage-app-reboot", &backing)?;
    verify_storage_cat(&mut reader, &updated)?;
    halt_storage_shell(reader)?;

    // One commit per write fills the file before the final patch alternates the slot.
    let preceding_writes = MAX_SAVED_FILE_TEXT / MAX_FILE_WRITE_CHUNK;
    let newest = CATALOG_SECTORS[preceding_writes % CATALOG_SECTORS.len()];
    write_test_sector(
        &backing,
        newest + 1 + (PATCH_OFFSET / SECTOR_BYTES) as u32,
        &[0; SECTOR_BYTES],
    )?;
    let mut reader = open_storage_shell(disk, "storage-app-recovery", &backing)?;
    verify_storage_cat(&mut reader, &original)?;
    halt_storage_shell(reader)?;
    fs::remove_file(backing)?;
    Ok(())
}

fn open_storage_shell(disk: &Path, case: &str, backing: &Path) -> Result<Guest> {
    let mut guest = Guest::start_with_storage(disk, case, Some(backing))?;
    guest.prompt(1)?;
    guest.send(b"run shell\r")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    Ok(guest)
}

fn halt_storage_shell(mut guest: Guest) -> Result<()> {
    guest.send(b"exit\r")?;
    guest.prompt(2)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn without_child_wait(trace: &str, id: usize) -> String {
    // The timer can run a child before the shell reaches wait, so its log
    // can appear inside the byte-by-byte console output.
    trace.replace(&format!("Task wait: id={id} blocked\n"), "")
}

fn verify_writer(trace: &str, id: usize, expected: &str) -> Result<()> {
    let trace = without_child_wait(trace, id);
    if !trace.contains(&format!("{expected}\r\n")) || !trace.ends_with("Program exited.\r\n") {
        return Err(format!("unexpected response from storage writer: {trace:?}").into());
    }
    Ok(())
}

fn verify_storage_cat(guest: &mut Guest, expected: &str) -> Result<()> {
    let trace = guest.command_at_prompt(SHELL_PROMPT, b"run storage-cat.elf archive.txt\r", 1)?;
    let trace = without_child_wait(&trace, 2);
    if !trace.contains(&format!("\n{expected}\r\n")) || !trace.ends_with("Program exited.\r\n") {
        return Err(format!(
            "cat did not read the expected full file. See {}",
            guest.log.display()
        )
        .into());
    }
    Ok(())
}

fn write_test_sector(path: &Path, sector: u32, data: &Sector) -> Result<()> {
    let mut file = fs::OpenOptions::new().write(true).open(path)?;
    file.seek(SeekFrom::Start(u64::from(sector) * SECTOR_BYTES as u64))?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn verify_return(demo: &str, reused: usize, status: &str) -> Result<()> {
    if !demo.starts_with("run\r\nStarting task demo.\r\n")
        || !demo
            .lines()
            .any(|line| line == format!("Demo frames: {reused} reused"))
        || !demo.ends_with(&format!("{status}\r\n"))
    {
        return Err(
            format!("expected console return after demo with {reused} recycled frames").into(),
        );
    }
    Ok(())
}

fn task_demo_started(trace: &str) -> bool {
    trace
        .lines()
        .any(|line| line.starts_with("Task ") || line.starts_with("Scheduler:"))
}

struct Guest {
    child: Child,
    log: PathBuf,
    deadline: Instant,
}

impl Guest {
    fn start(disk: &Path, case: &str) -> Result<Self> {
        Self::start_with_storage(disk, case, None)
    }

    fn start_with_storage(disk: &Path, case: &str, backing: Option<&Path>) -> Result<Self> {
        Self::start_with_io(disk, case, backing, false)
    }

    fn start_with_io(
        disk: &Path,
        case: &str,
        backing: Option<&Path>,
        monitor: bool,
    ) -> Result<Self> {
        let mut command = qemu(disk, 128)?;
        if let Some(backing) = backing {
            storage::attach(&mut command, backing)?;
        }
        Self::start_configured(command, disk, case, monitor)
    }

    fn start_configured(command: Command, disk: &Path, case: &str, monitor: bool) -> Result<Self> {
        Self::launch(command, disk, case, monitor, false)
    }
    fn launch(
        mut command: Command,
        disk: &Path,
        case: &str,
        monitor: bool,
        server: bool,
    ) -> Result<Self> {
        let log = disk.with_extension(format!("{case}.serial"));
        fs::File::create(&log)?;
        if server {
            command.args([
                "-chardev",
                &format!(
                    "stdio,id=console,mux=on,signal=off,logfile={}",
                    log.display()
                ),
                "-serial",
                "chardev:console",
                "-monitor",
                "chardev:console",
            ]);
        } else if monitor {
            command.args([
                "-serial",
                &format!("file:{}", log.display()),
                "-monitor",
                "stdio",
            ]);
        } else {
            command.args([
                "-chardev",
                &format!("stdio,id=console,signal=off,logfile={}", log.display()),
                "-serial",
                "chardev:console",
            ]);
        }
        if !server {
            command.args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"]);
        }
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            log,
            deadline: Instant::now() + Duration::from_secs(60),
        })
    }

    fn capture(&mut self, path: &Path) -> Result<()> {
        if let Err(error) = fs::remove_file(path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error.into());
        }
        self.send(format!("screendump {}\n", path.display()).as_bytes())
    }

    fn keys(&mut self, keys: &[&str]) -> Result<()> {
        for key in keys {
            self.send(format!("sendkey {key} 25\n").as_bytes())?;
            thread::sleep(Duration::from_millis(60));
        }
        Ok(())
    }

    fn trace(&self) -> Result<String> {
        Ok(String::from_utf8_lossy(&fs::read(&self.log)?).into_owned())
    }

    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.child
            .stdin
            .as_mut()
            .ok_or("missing serial input")?
            .write_all(bytes)?;
        Ok(())
    }

    fn command(&mut self, bytes: &[u8], prompts: usize) -> Result<String> {
        self.command_at_prompt(PROMPT, bytes, prompts)
    }

    fn command_at_prompt(&mut self, marker: &str, bytes: &[u8], prompts: usize) -> Result<String> {
        self.send(bytes)?;
        let trace = self.prompt_text(marker, prompts + 1)?;
        if trace.matches(marker).count() != prompts + 1 {
            return Err(format!(
                "unexpected extra console prompt. See {}",
                self.log.display()
            )
            .into());
        }
        Ok(trace
            .split(marker)
            .nth(prompts)
            .ok_or("missing console response")?
            .to_owned())
    }

    fn prompt(&mut self, count: usize) -> Result<String> {
        self.prompt_text(PROMPT, count)
    }

    fn prompt_text(&mut self, marker: &str, count: usize) -> Result<String> {
        loop {
            let trace = self.trace()?;
            if trace.matches(marker).count() >= count {
                return Ok(trace);
            }
            if self.child.try_wait()?.is_some() || Instant::now() >= self.deadline {
                return Err(format!(
                    "console did not reach prompt {count}. See {}",
                    self.log.display()
                )
                .into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn exit(&mut self, expected: i32) -> Result<String> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                let trace = self.trace()?;
                println!("{trace}\nQEMU {status}");
                if status.code() == Some(expected) {
                    return Ok(trace);
                }
                return Err(format!(
                    "console expected QEMU exit {expected}. See {}",
                    self.log.display()
                )
                .into());
            }
            if Instant::now() >= self.deadline {
                return Err(
                    format!("console guest did not exit. See {}", self.log.display()).into(),
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod vfs_tests {
    use super::{repository_launch_ok, vfs_response};

    #[test]
    fn repository_launch_ignores_only_the_spawned_child_wait() {
        let prefix =
            "pkg run echo guest repository\r\nTask spawn: id=8 executable=disk reused=13\n";
        let suffix = "Task 2 exit: CPL=3 status=0\nProgram exited.\r\n";
        let body = "guest repository\r\n";
        let wait = "Task wait: id=8 blocked\n";
        let clean = format!("{prefix}{body}{suffix}");
        assert!(repository_launch_ok(&clean));
        for i in 0..=body.len() {
            let trace = format!("{prefix}{}{wait}{}{suffix}", &body[..i], &body[i..]);
            assert!(repository_launch_ok(&trace));
        }
        let split = format!("{prefix}guest repository{wait}\r\n{suffix}");
        assert!(!repository_launch_ok(
            &split.replace("wait: id=8", "wait: id=9")
        ));
        assert!(!repository_launch_ok(&clean.replace(body, "wrong\r\n")));
        assert!(!repository_launch_ok(
            &clean.replace("Program exited.", "Program failed.")
        ));
    }

    #[test]
    fn removes_scheduler_output_between_application_bytes() {
        let trace = "Task spawn: id=3 executable=disk reused=10\ngTask wait: id=3 blocked\npt package persisted\r\nProgram exited.\r\n";
        assert_eq!(
            vfs_response(trace),
            "Task spawn: id=3 executable=disk reused=10\r\ngpt package persisted\r\nProgram exited."
        );
    }
}
