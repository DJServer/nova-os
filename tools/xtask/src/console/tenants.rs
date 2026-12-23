//! Milestone 105: run the resource-domain supervisor's scale scenario from
//! the boot console. 64 tenants each run a task with two mailboxes and
//! answer a request, an adversary takes every mailbox entry that no
//! guarantee reserves, every tenant still gets its guaranteed mailbox, and
//! teardown returns every frame and entry.

use std::{path::Path, time::Duration};

use super::Guest;
use crate::Result;

/// The tenants of the scenario.
const TENANTS: usize = 64;
/// The mailboxes the supervisor's tree offers, of which each tenant is
/// guaranteed three.
const MAILBOXES: usize = 512;
const GUARANTEED: usize = 3;

pub fn test(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "tenants")?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(240);
    guest.prompt(1)?;
    // Each run starts from a fresh tree, so a second run repeats the first.
    for run in 1..=2 {
        let trace = guest.command(b"run tenants\r", run)?;
        verify(&trace)
            .map_err(|error| format!("run {run}: {error}. See {}", guest.log.display()))?;
        if trace.contains("Runtime lock: ") || trace.contains("AP loans: ") {
            return Err("a single-CPU guest used an AP".into());
        }
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    // With four CPUs, an AP checks the runtime under the kernel lock while
    // the BSP runs every tenant (ADR 0111).
    let command = crate::qemu_with_cpus(disk, 128, "none", 4)?;
    let mut guest = Guest::start_configured(command, disk, "tenants-smp", false)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(240);
    guest.prompt(1)?;
    let trace = guest.command(b"run tenants\r", 1)?;
    let log = guest.log.clone();
    super::four_cpus(verify(&trace), &log)?;
    // The supervisor and its 64 tenants are live at once.
    let snapshots = super::four_cpus(super::verify_runtime_lock(&trace, TENANTS as u64 + 1), &log)?;
    let loans = super::four_cpus(super::verify_loans(&trace), &log)?;
    // The tenants' mailbox calls and yields need only the runtime, so their
    // APs serve most of them (ADR 0113), and the tenants wait on their
    // mailboxes from their APs (ADR 0114).
    // The grower's heap growth is served on its AP too, and resumes its
    // slice without a fault (ADR 0117).
    // Tenants create their mailboxes from their APs too (ADR 0119).
    if loans.served <= loans.calls
        || loans.waited == 0
        || loans.heaps == 0
        || loans.objects == 0
        || loans.faults != 0
    {
        return Err(format!(
            "four CPUs: APs served {} tenant calls, {} of them waits, {} heap changes and {} object calls, and restarted {} on the BSP after {} faults. See {}",
            loans.served,
            loans.waited,
            loans.heaps,
            loans.objects,
            loans.calls,
            loans.faults,
            log.display()
        )
        .into());
    }
    // Tenants join their APs' run queues, and each AP mostly takes its own
    // (ADR 0118).
    let placement = super::four_cpus(super::verify_placement(&trace), &log)?;
    // The common loan verifier accounts for both possible wake sources.
    if placement.own == 0 || placement.own < placement.stolen {
        return Err(format!(
            "four CPUs: {} tenants were queued on APs, which took {} from their own queues and stole {}; the BSP idled {} times and was woken {} times by APs. See {}",
            placement.placed,
            placement.own,
            placement.stolen,
            loans.idled,
            loans.wakes,
            log.display()
        )
        .into());
    }
    println!(
        "Tenants: APs took {} tenant slices from their own run queues and stole {}.",
        placement.own, placement.stolen
    );
    // The hoarder destroys its churned mailboxes from its AP, and the BSP
    // flushes their record pages before it touches mailboxes again
    // (ADR 0119).
    // Tenants' slices on APs are charged there (ADR 0121).
    let time = super::four_cpus(super::verify_cpu_time(&trace), &log)?;
    if time.aps == 0 {
        return Err(format!(
            "four CPUs: no CPU time was charged on an AP. See {}",
            log.display()
        )
        .into());
    }
    let (unmaps, flushes) = super::four_cpus(super::verify_object_pages(&trace), &log)?;
    if unmaps < 64 || flushes == 0 {
        return Err(format!(
            "four CPUs: APs unmapped {unmaps} object pages and the BSP flushed {flushes} times. See {}",
            log.display()
        )
        .into());
    }
    println!(
        "Tenants: APs unmapped {unmaps} object pages, and the BSP flushed stale translations {flushes} times."
    );
    println!(
        "Tenants: an AP checked {snapshots} runtime snapshots and APs ran {} tenant slices and served {} calls, {} of them mailbox waits and {} heap changes, on four CPUs; the BSP idled {} times, woken {} times by APs and {} times by the PIT, and recalled {} running tasks.",
        loans.slices,
        loans.served,
        loans.waited,
        loans.heaps,
        loans.idled,
        loans.wakes,
        loans.idle_ticks,
        loans.recalled
    );
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn verify(trace: &str) -> Result<()> {
    if !trace.starts_with("run tenants\r\nStarting tenants.\r\n")
        || !trace.ends_with("\r\nTenants completed.\r\n")
        || trace.contains("FAILED")
        || trace.contains("User FAULT")
        || trace.contains("PANIC")
    {
        return Err("the scale scenario did not complete".into());
    }
    let free = MAILBOXES - TENANTS * GUARANTEED;
    in_order(
        trace,
        &[
            "Tenants: the tree holds ",
            " frames, 1277 tasks and 512 mailboxes.",
            "Domain create: id=2 parent=0 task=1",
            "Domain spawn: task=2 domain=2",
            "Domain create: id=65 parent=0 task=1",
            "Domain spawn: task=65 domain=65",
            "Tenants: 64 tenants each run a task with 2 mailboxes.",
            "Tenants: every tenant answered its request.",
            "Tenants: each tenant holds 14 frames, 1 task, 2 mailboxes and 2 grants; the root holds ",
            "Domain create: id=66 parent=0 task=1",
            "Domain spawn: task=66 domain=66",
            &format!(
                "Tenants: the adversary created and destroyed 64 mailboxes, then created {free} before the kernel refused."
            ),
            &format!(
                "Tenants: the adversary holds {free} mailboxes; every tenant still created its guaranteed third."
            ),
            // The hoarder then creates a subdomain to say that it reported
            // (ADR 0123), whose record takes one more frame.
            "Task cancel: id=66",
            &format!(
                "Domain destroy: id=66 domains=2 tasks=1 frames={}",
                free + 13
            ),
            "Task cancel: id=2",
            "Domain destroy: id=2 domains=1 tasks=1 frames=15",
            "Task cancel: id=65",
            "Domain destroy: id=65 domains=1 tasks=1 frames=15",
            "Tenants: teardown cancelled 65 tasks and returned ",
            // A tenant's heap grows past the former 16-page constant until
            // its domain's limit of 1024 frames: its task's 12 frames, a
            // directory, two leaves and 1009 pages (ADR 0106). It then
            // trades a page for a subdomain to say that it reported
            // (ADR 0113).
            "Domain spawn: task=67 domain=2",
            "Tenants: the grower's heap reached 1009 pages and 3 tables in 1024 of 1024 frames.",
            "Task cancel: id=67",
            "Domain destroy: id=2 domains=2 tasks=1 frames=1024",
            "Tenants: the grower's teardown returned 1025 frames; the root holds ",
        ],
    )?;
    // Every tenant answered, every one held a running task in its own paged
    // slot, and every tenant and the adversary were torn down.
    let checks = [
        ("Mailbox receive: ", 2 * TENANTS),
        ("Domain spawn: ", TENANTS + 2),
        ("Task cancel: ", TENANTS + 2),
        ("Domain destroy: ", TENANTS + 2),
        // The hoarder also created and destroyed 64 mailboxes (ADR 0119).
        ("Mailbox create: ", 3 * TENANTS + free + 64),
        ("Mailbox destroy: ", 3 * TENANTS + free + 64),
    ];
    for (prefix, expected) in checks {
        let count = trace
            .lines()
            .filter(|line| line.starts_with(prefix))
            .count();
        if count != expected {
            return Err(format!("{count} lines start with {prefix:?}, not {expected}").into());
        }
    }
    let held = number_after(trace, "Tenants: each tenant holds ", "the root holds ")?;
    let returned = number_after(trace, "Tenants: teardown cancelled ", "returned ")?;
    let start = number_after(trace, "Tenants: teardown cancelled ", "the root holds ")?;
    if held != start + TENANTS as u64 * 15 || returned != held - start {
        return Err(format!(
            "the root held {held} frames with the tenants, {start} without, and teardown returned {returned}"
        )
        .into());
    }
    Ok(())
}

/// Require `lines` to appear in order, each after the previous one.
fn in_order(trace: &str, lines: &[&str]) -> Result<()> {
    let mut rest = trace;
    for line in lines {
        let (_, after) = rest
            .split_once(line)
            .ok_or_else(|| format!("missing {line:?} in order"))?;
        rest = after;
    }
    Ok(())
}

/// The decimal number after `key` on the first line that starts with
/// `prefix`.
fn number_after(trace: &str, prefix: &str, key: &str) -> Result<u64> {
    let line = trace
        .lines()
        .find(|line| line.starts_with(prefix))
        .ok_or_else(|| format!("missing {prefix:?}"))?;
    let digits: String = line
        .split_once(key)
        .ok_or_else(|| format!("missing {key:?} in {line:?}"))?
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Ok(digits.parse()?)
}

pub fn test_wait_queue(control: &Path, queued: &Path) -> Result<()> {
    for cpus in [4, 8] {
        for (disk, mode) in [(control, "exclusive"), (queued, "fifo")] {
            run_scale(disk, cpus, true, false)?;
            let trace =
                std::fs::read_to_string(disk.with_extension(format!("task-scale-{cpus}.serial")))?;
            let close = crate::serial_value(&trace, "Wait close: ")?;
            let (park, seen) = close.split_once(' ').ok_or("missing close mask")?;
            let before = trace
                .split_once("Wait sample: ")
                .ok_or("missing wait sample")?
                .0;
            let registration = format!("Mailbox wait: handle={park}");
            let registered = before.lines().filter(|line| *line == registration).count();
            if seen.parse::<u64>()? != (1 << 20) - 1
                || registered != if mode == "fifo" { 20 } else { 1 }
            {
                return Err(format!(
                    "invalid {mode} receiver group {registered}, close mask {seen}"
                )
                .into());
            }
            let sample = crate::serial_value(&trace, "Wait sample: ")?;
            let fields = sample
                .split_whitespace()
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let [elapsed, cpu] = fields[..] else {
                return Err("invalid wait observation".into());
            };
            if elapsed < 200_000_000
                || (mode == "fifo" && cpu != 0)
                || (mode == "exclusive" && cpu == 0)
            {
                return Err(format!("unexpected {mode} wait observation {sample}").into());
            }
            println!("Wait comparison {cpus} {mode} {elapsed} {cpu}");
        }
    }
    Ok(())
}

/// Run the same work on 1, 2, 4 and 8 CPUs without the observer. The guest
/// checks every result. Times are reported, not gated: host load moves them.
pub fn test_fixed_work(disk: &Path) -> Result<()> {
    println!("work vCPU median_us min_us max_us speedup");
    let mut base = [0; 2];
    for cpus in [1, 2, 4, 8] {
        let command = crate::qemu_with_cpus(disk, 256, "none", cpus)?;
        let mut guest =
            Guest::start_configured(command, disk, &format!("fixed-work-{cpus}"), false)?;
        guest.deadline = std::time::Instant::now() + Duration::from_secs(120);
        guest.prompt(1)?;
        let trace = guest.command(b"run unobserved\r", 1)?;
        guest.send(b"halt\r")?;
        guest.exit(59)?;
        if !trace.contains("Fixed work: race completed") || !trace.contains("Tenants completed.") {
            return Err(format!("fixed work failed on {cpus} CPUs").into());
        }
        // Waits and answers must not all need the scheduler lock where
        // several APs serve the exchange. One CPU lends no task.
        if cpus > 1 {
            let line =
                crate::serial_value(&trace, "AP mailbox waits and answers without runtime: ")?;
            println!("local {cpus} {line}");
            if cpus >= 4 && line.split(' ').any(|count| count == "0") {
                return Err(format!("no mailbox call avoided the runtime on {cpus} CPUs").into());
            }
        }
        for (base, name) in base.iter_mut().zip(["compute", "exchange"]) {
            let prefix = format!("Fixed work: {name} ");
            let mut times = trace
                .lines()
                .filter_map(|line| line.strip_prefix(&prefix)?.split_once(' '))
                // The first round also places the workers on their CPUs.
                .filter(|(round, _)| *round != "0")
                .map(|(_, time)| time.parse::<u64>())
                .collect::<std::result::Result<Vec<_>, _>>()?;
            times.sort_unstable();
            if times.len() != 6 || times[0] == 0 {
                return Err(format!("{name}: {} rounds on {cpus} CPUs", times.len()).into());
            }
            let median = (times[2] + times[3]) / 2;
            if cpus == 1 {
                *base = median;
            }
            println!(
                "{name} {cpus} {} {} {} {:.2}",
                median / 1000,
                times[0] / 1000,
                times[5] / 1000,
                *base as f64 / median as f64
            );
        }
    }
    Ok(())
}

/// Boot the image for physical machines the way it starts there: the loader
/// menu times out into the 8-CPU entry, and nothing types a command.
pub fn test_fixed_work_image(disk: &Path) -> Result<()> {
    const LAST: &str = "Record this screen.";
    for cpus in [1, 4, 8] {
        let command = crate::qemu_with_cpus(disk, 256, "none", cpus)?;
        let mut guest = Guest::start_configured(command, disk, &format!("hardware-{cpus}"), false)?;
        guest.deadline = std::time::Instant::now() + Duration::from_secs(180);
        let trace = guest.prompt_text(LAST, 1)?;
        for line in [
            &format!("CPUs: {cpus} of {cpus} in use"),
            "Fixed work: race completed",
            "Result: compute median ",
            "Result: exchange median ",
            "Tenants completed.",
        ] {
            if !trace.contains(line) {
                return Err(format!("{cpus} CPUs: missing {line:?}").into());
            }
        }
        for line in trace
            .lines()
            .filter(|line| line.starts_with("Result: ") || line.starts_with("APIC timer: "))
        {
            println!("{cpus} {line}");
        }
    }
    Ok(())
}

pub fn test_task_scale(disk: &Path) -> Result<()> {
    for cpus in [1, 2, 4, crate::matrix_high()] {
        run_scale(disk, cpus, true, false)?;
    }
    Ok(())
}

/// One diagnostic arm. Cross-arm coverage still requires profile-lock.
pub fn profile_case(disk: &Path, cpus: u32, observed: bool) -> Result<()> {
    run_scale(disk, cpus, observed, true).map(|_| ())
}

pub fn profile_lock(disk: &Path) -> Result<()> {
    let mut covered = [false; 3];
    for cpus in [4, crate::matrix_high()] {
        for observed in [false, true] {
            let counts = run_scale(disk, cpus, observed, true)?;
            for (seen, count) in covered.iter_mut().zip(counts) {
                *seen |= count != 0;
            }
        }
    }
    if !covered.into_iter().all(|seen| seen) {
        return Err(
            format!("missing mixed payer switches (yield, timer, priority): {covered:?}").into(),
        );
    }
    Ok(())
}

fn run_scale(disk: &Path, cpus: u32, observed: bool, profile: bool) -> Result<[u64; 3]> {
    let mut payers = [0; 3];
    let command = crate::qemu_with_cpus(disk, 256, "none", cpus)?;
    let case = if profile {
        format!("lock-{cpus}-{observed}")
    } else {
        format!("task-scale-{cpus}")
    };
    let mut guest = Guest::start_configured(command, disk, &case, false)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(600);
    guest.prompt(1)?;
    let cmd: &[u8] = if observed {
        b"run tenants\r"
    } else {
        b"run unobserved\r"
    };
    let trace = guest.command(cmd, 1)?;
    if cpus > 1 && observed {
        super::verify_runtime_lock(&trace, 1)?;
    }
    if profile {
        let settlements =
            crate::serial_value(&trace, "BSP concurrent settlements: ")?.parse::<u64>()?;
        if !observed && settlements == 0 {
            return Err("no AP settlements during detached BSP ownership".into());
        }
        let inspections = crate::serial_value(&trace, "BSP pair inspections: ")?.parse::<u64>()?;
        if observed != (inspections != 0) {
            return Err(format!("BSP pair inspections {inspections}, observer {observed}").into());
        }
        let mixed = crate::serial_value(&trace, "BSP mixed switches: ")?;
        let counts = mixed
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let &[yields, timers, overlap, admissions] = counts.as_slice() else {
            return Err("invalid BSP switch counters".into());
        };
        let extended = crate::serial_value(&trace, "BSP restart windows: ")?.parse::<u64>()?;
        if extended > admissions || (!observed && extended == 0) {
            return Err(
                format!("invalid restart windows {extended} of {admissions} admissions").into(),
            );
        }
        let (decisions, retained) = verify_decisions(
            crate::serial_value(&trace, "BSP decisions: ")?,
            yields,
            timers,
        )?;
        let paths = verify_paths(
            crate::serial_value(&trace, "BSP paths: ")?,
            decisions,
            yields,
            timers,
            retained,
        )?;
        let handoffs = verify_shared(crate::serial_value(&trace, "BSP shared outcomes: ")?, paths)?;
        verify_destinations(
            crate::serial_value(&trace, "BSP handoff destinations: ")?,
            handoffs,
        )?;
        let [parent_y, parent_t] = supervisor_turns(
            crate::serial_value(&trace, "BSP worker peers: ")?,
            yields,
            timers,
        )?;
        payers = verify_payers(
            crate::serial_value(&trace, "BSP mixed payers: ")?,
            crate::serial_value(&trace, "Scale: sibling progress ")?,
            parent_y,
            parent_t,
        )?;
        let [elapsed, first, second] =
            payer_counts(crate::serial_value(&trace, "Scale: timed progress ")?)?;
        if !(1..=10_000_000_000).contains(&elapsed) || first.min(second) == 0 {
            return Err("timed siblings failed to progress".into());
        }
        verify_timer_tenants(&trace)?;
        verify_pressure(
            crate::serial_value(&trace, "BSP remote competition: ")?,
            crate::serial_value(&trace, "Scale: pressure progress ")?,
            crate::serial_value(&trace, "Scale: minimum pressure CPU ")?,
            yields,
            timers,
        )?;
        let total = yields.checked_add(timers).ok_or("BSP switch overflow")?;
        let supervised = parent_y + parent_t;
        verify_bsp_queue(
            crate::serial_value(&trace, "BSP queue: ")?,
            supervised,
            parent_t,
        )?;
        let renewals = crate::serial_value(&trace, "BSP service renewals: ")?.parse::<u64>()?;
        let fifo = crate::serial_value(&trace, "BSP FIFO renewals: ")?.parse::<u64>()?;
        verify_renewals(renewals, fifo, supervised)?;
        for prefix in [
            "Scale: 8 single clock yields in ",
            "Scale: 512 competing clock yields in ",
        ] {
            let elapsed = crate::serial_value(&trace, prefix)?
                .strip_suffix(" ns.")
                .ok_or("missing competing yield duration")?
                .parse::<u64>()?;
            if !(1..=10_000_000_000).contains(&elapsed) {
                return Err(format!("invalid yield duration for {prefix}").into());
            }
        }
        let first = verify_turns(
            crate::serial_value(&trace, "BSP turns: ")?,
            admissions,
            total,
            observed,
        )?;
        let offers = verify_offers(
            crate::serial_value(&trace, "BSP restart offers: ")?,
            admissions,
            first,
        )?;
        verify_last_returns(crate::serial_value(&trace, "BSP last returns: ")?, offers)?;
        if overlap > total || (!observed && (yields == 0 || timers == 0 || overlap == 0)) {
            return Err(format!("mixed BSP coverage: {mixed}").into());
        }
        let attempts = check_profile(&trace, observed)?;
        let loans = super::verify_loans(&trace)?;
        let queued = crate::serial_value(&trace, "AP task queue switches: ")?.parse::<u64>()?;
        let recalled = crate::serial_value(&trace, "AP policy recalls: ")?.parse::<u64>()?;
        let direct = crate::serial_value(&trace, "AP direct switches: ")?.parse::<u64>()?;
        let reused = crate::serial_value(&trace, "AP resident switches: ")?.parse::<u64>()?;
        let timers = crate::serial_value(&trace, "AP timer switches: ")?.parse::<u64>()?;
        let ticks = crate::serial_value(&trace, "BSP local ticks: ")?.parse::<u64>()?;
        let windows = crate::serial_value(&trace, "BSP window calls: ")?.parse::<u64>()?;
        if windows < 1280 {
            return Err(
                format!("only {windows} BSP frame window transactions for 1280 spawns").into(),
            );
        }
        let admissions =
            crate::serial_value(&trace, "AP empty queue admissions: ")?.parse::<u64>()?;
        if admissions == 0 {
            return Err("no ordinary admissions to empty AP queues".into());
        }
        let replies = crate::serial_value(&trace, "BSP mailbox replies: ")?.parse::<u64>()?;
        if replies == 0 {
            return Err("no direct mailbox replies delivered to BSP".into());
        }
        let migratable = crate::serial_value(&trace, "BSP migratable ticks: ")?.parse::<u64>()?;
        if migratable == 0 || migratable > ticks {
            return Err(format!("invalid migratable BSP ticks {migratable} of {ticks}").into());
        }
        if queued == 0 || queued > reused || recalled == 0 {
            return Err(format!(
                "task queue coverage: {queued} switches, {reused} reuses, {recalled} recalls"
            )
            .into());
        }
        verify_direct(
            loans.slices,
            loans.yielded,
            loans.preempted,
            direct,
            reused,
            timers,
        )?;
        let weighted = crate::serial_value(&trace, "AP weighted switches: ")?.parse::<u64>()?;
        if weighted == 0 || weighted > queued {
            return Err(format!("invalid weighted AP switches {weighted} of {queued}").into());
        }
        verify_relays(
            crate::serial_value(&trace, "AP competing yields: ")?.parse()?,
            queued,
            loans.slices - direct,
            direct - timers,
        )?;
        let transfers = crate::serial_value(&trace, "AP mailbox transfers without runtime: ")?
            .parse::<u64>()?;
        let waits = crate::serial_value(&trace, "AP mailbox waits and answers without runtime: ")?
            .split(' ')
            .next()
            .unwrap_or_default()
            .parse::<u64>()?;
        let local = crate::serial_value(&trace, "AP yields within slice: ")?.parse::<u64>()?;
        verify_call_attempts(
            loans
                .served
                .checked_sub(local)
                .ok_or("invalid local yield count")?,
            loans.yielded,
            transfers,
            waits,
            loans.calls,
            attempts,
        )?;
        println!("Lock profile: {cpus} CPUs observer={observed}");
    }
    super::verify_cpu_time(&trace)?;
    if trace.matches("Domain spawn: task=").count() != 1280 + TENANTS + 16
        || !trace.contains("Buffers: 1024 live across 16 owners, overflow refused, all reclaimed.")
        || !trace
            .contains("Tables: 2557 task slots, 2046 domains, 1024 mailboxes, 1024 buffer slots.")
        || !trace.contains("Scale: 64 peak replies in ")
        || trace.contains("FAILED")
        || !trace.contains("Tenants completed.")
        || trace.matches("Task cancel: id=").count() != 1280 + 16
        || !trace.contains("Scale: 1281 tasks including supervisor, 3904 grants.")
        || !trace.contains("revoked=1280")
        || !trace.contains("revoked=64 frames=")
        || !trace.contains("Scale: 1280 cancelled,")
    {
        return Err(format!("task scale failed, see {}", guest.log.display()).into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(payers)
}

// Every first pass has one primary and at most seven fresh successors.
// Reclaimed resident turns can exceed the number of fresh offers.
fn verify_relays(relays: u64, queued: u64, starts: u64, yields: u64) -> Result<()> {
    if relays == 0 || relays > queued.min(starts).min(yields) {
        return Err(format!("invalid AP competing yields {relays} for {queued} queue switches, {starts} starts and {yields} direct yields").into());
    }
    Ok(())
}

#[test]
fn competing_yields_need_a_fresh_start_and_a_local_switch() {
    assert!(verify_relays(2, 2, 2, 2).is_ok());
    assert!(verify_relays(0, 2, 2, 2).is_err());
    assert!(verify_relays(2, 1, 2, 2).is_err());
    assert!(verify_relays(2, 2, 1, 2).is_err());
    assert!(verify_relays(2, 2, 2, 1).is_err());
}

fn verify_direct(
    slices: u64,
    yielded: u64,
    preempted: u64,
    direct: u64,
    reused: u64,
    timers: u64,
) -> Result<()> {
    if reused == 0
        || direct == 0
        || direct >= slices
        || timers > direct
        || timers > preempted
        || direct - timers > yielded
        || reused > direct
        || direct - reused > (slices - direct).saturating_mul(7)
    {
        return Err(format!("invalid direct switch count {direct} for {slices} slices").into());
    }
    Ok(())
}

#[test]
fn direct_switches_require_a_primary_and_a_valid_stop() {
    assert!(verify_direct(10, 8, 1, 9, 2, 1).is_ok());
    assert!(verify_direct(10, 8, 1, 7, 0, 1).is_err());
    assert!(verify_direct(10, 8, 1, 9, 1, 1).is_err());
    assert!(verify_direct(10, 8, 1, 9, 2, 2).is_err());
    assert!(verify_direct(10, 7, 1, 9, 2, 1).is_err());
    assert!(verify_direct(10, 8, 1, 9, 10, 1).is_err());
    assert!(verify_direct(10, 8, 1, 0, 0, 0).is_err());
}

// A worker retries occupied mailboxes by yielding. That workload must
// finish more table-only calls than runtime call attempts. Restarts may
// have polled before recall, or bypassed the shared path entirely. A wait
// parked under its endpoint alone (ADR 0180) attempts no runtime call.
fn verify_call_attempts(
    served: u64,
    yielded: u64,
    transfers: u64,
    waits: u64,
    restarted: u64,
    attempts: u64,
) -> Result<()> {
    let shared = served
        .checked_sub(yielded)
        .and_then(|n| n.checked_sub(transfers))
        .and_then(|n| n.checked_sub(waits))
        .ok_or("local calls exceed served calls")?;
    if yielded <= restarted
        || transfers <= restarted
        || transfers <= attempts
        || !(shared..=shared.saturating_add(restarted)).contains(&attempts)
    {
        return Err(format!("AP lock profile: {attempts} attempts, {served} served, {yielded} yielded, {transfers} table-only, {restarted} restarted").into());
    }
    Ok(())
}

#[test]
fn local_calls_bypass_the_runtime_even_with_restarts() {
    for attempts in [10, 11, 12] {
        verify_call_attempts(100, 40, 50, 0, 2, attempts).unwrap();
    }
    for attempts in [9, 13, 50, 60, 100] {
        assert!(verify_call_attempts(100, 40, 50, 0, 2, attempts).is_err());
    }
    assert!(verify_call_attempts(100, 40, 61, 0, 2, 0).is_err());
    assert!(verify_call_attempts(100, 40, 50, 6, 2, 4).is_ok());
    assert!(verify_call_attempts(100, 40, 50, 6, 2, 3).is_err());
    assert!(verify_call_attempts(100, 40, 50, 6, 2, 7).is_err());
    assert!(verify_call_attempts(100, 40, 50, 11, 2, 0).is_err());
    assert!(verify_call_attempts(100, 2, 90, 0, 2, 8).is_err());
    assert!(verify_call_attempts(100, 40, 3, 0, 2, 57).is_err());
}

fn check_profile(trace: &str, observed: bool) -> Result<u64> {
    if !observed {
        if trace.contains("Runtime lock:") || trace.contains("Runtime tickets:") {
            return Err("unexpected observer".into());
        }
        let line = crate::serial_value(trace, "Unobserved tickets: ")?;
        let (waits, total) = line
            .trim_end_matches('.')
            .split_once(" waits in ")
            .ok_or("missing tickets")?;
        let total = total.parse::<u64>()?;
        if total == 0 || waits.parse::<u64>()? > total {
            return Err("invalid ticket count".into());
        }
    } else if trace.contains("Unobserved tickets:") {
        return Err("mixed observer modes".into());
    }
    let mut attempts = 0;
    for name in ["wait", "hold", "select", "ap_wait"] {
        let prefix = format!("METRIC {name} ");
        let mut rows = trace.lines().filter_map(|l| l.strip_prefix(&prefix));
        let row = rows.next().ok_or_else(|| format!("missing {name}"))?;
        let values = row
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if rows.next().is_some()
            || values.len() != 5
            || values[0] == 0
            || values[4] == 0
            || !values[1..].is_sorted()
        {
            return Err(format!("invalid {name} histogram").into());
        }
        if name == "ap_wait" {
            attempts = values[0];
        }
    }
    Ok(attempts)
}

#[test]
fn profile_requires_complete_distributions_and_separate_modes() {
    let rows = "METRIC wait 10 2 4 6 8\nMETRIC hold 8 1 3 3 5\nMETRIC select 6 1 2 3 4\nMETRIC ap_wait 1 3 3 3 3\n";
    let off = format!("Unobserved tickets: 4 waits in 9.\n{rows}");
    assert!(check_profile(&off, false).is_ok());
    assert!(check_profile(&off, true).is_err());
    assert!(check_profile(rows, false).is_err());
    assert!(check_profile(&off.replace("4 waits", "10 waits"), false).is_err());
    assert!(check_profile(&off.replace("hold 8", "hold 0"), false).is_err());
    assert!(check_profile(&off.replace("1 3 3 5", "1 4 3 5"), false).is_err());
    assert!(check_profile(&off.replace("ap_wait", "hold"), false).is_err());
    assert!(check_profile(&off.replace("select", "hold"), false).is_err());
    assert!(
        check_profile(
            &format!("{off}Runtime lock: AP 1 observes the program."),
            false
        )
        .is_err()
    );
}

fn verify_decisions(line: &str, yields: u64, timers: u64) -> Result<(u64, u64)> {
    let rows = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [attempts, inactive, withdrawn, expired, policy, retained] = rows[..] else {
        return Err("incomplete decision sample".into());
    };
    let sum = [
        inactive, withdrawn, expired, policy, retained, yields, timers,
    ]
    .into_iter()
    .try_fold(0_u64, u64::checked_add);
    if attempts == 0 || Some(attempts) != sum {
        return Err("dispatch decisions do not reconcile".into());
    }
    Ok((attempts, retained))
}

fn verify_paths(
    line: &str,
    total: u64,
    yields: u64,
    timers: u64,
    retained: u64,
) -> Result<[u64; 4]> {
    let rows = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [local_y, shared_y, probes_y, local_t, shared_t, probes_t] = rows[..] else {
        return Err("incomplete BSP path sample".into());
    };
    let valid = |shared, probes| shared <= probes && (shared == 0) == (probes == 0);
    if [local_y, shared_y, local_t, shared_t]
        .into_iter()
        .try_fold(0u64, u64::checked_add)
        != Some(total)
        || local_y < yields
        || local_t < timers.checked_add(retained).ok_or("local timer overflow")?
        || !valid(shared_y, probes_y)
        || !valid(shared_t, probes_t)
    {
        return Err(format!("BSP paths do not reconcile: {line}").into());
    }
    Ok([shared_y, probes_y, shared_t, probes_t])
}

fn verify_shared(line: &str, expected: [u64; 4]) -> Result<[(u64, u64); 3]> {
    let values = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if values.len() != 48 || values[5] != 0 {
        return Err("invalid shared outcome layout or throttled yield".into());
    }
    let mut totals = [0u64; 4];
    for (index, group) in values.as_chunks::<16>().0.iter().enumerate() {
        let base = if index == 0 { 0 } else { 2 };
        for (&events, &attempts) in group[..8].iter().zip(&group[8..]) {
            if attempts < events || (events == 0 && attempts != 0) {
                return Err("invalid shared outcome attempts".into());
            }
            for (sum, value) in totals[base..base + 2].iter_mut().zip([events, attempts]) {
                *sum = sum.checked_add(value).ok_or("shared outcome overflow")?;
            }
        }
    }
    if totals != expected {
        return Err(format!("shared outcomes {totals:?} disagree with paths {expected:?}").into());
    }
    Ok(core::array::from_fn(|i| {
        (values[16 * i + 4], values[16 * i + 12])
    }))
}

fn verify_destinations(line: &str, handoffs: [(u64, u64); 3]) -> Result<()> {
    let mut counts = line.split_whitespace();
    for (events, attempts) in handoffs {
        let mut total = 0u64;
        let mut retried = 0u64;
        for i in 0..6 {
            let n = counts
                .next()
                .ok_or("missing handoff destination")?
                .parse::<u64>()?;
            total = total.checked_add(n).ok_or("handoff destination overflow")?;
            if i >= 3 {
                retried += n;
            }
        }
        if total != events
            || attempts < events
            || retried > attempts - events
            || (retried == 0 && attempts != events)
        {
            return Err(format!("invalid handoff destinations {line}").into());
        }
    }
    if counts.next().is_some() {
        return Err("extra handoff destinations".into());
    }
    Ok(())
}

#[test]
fn handoff_destinations_cover_each_return_once_even_after_many_tickets() {
    let row = "1 2 3 0 0 0 0 0 0 1 2 0 0 0 0 0 0 0";
    let counts = [(6, 6), (3, 9), (0, 0)];
    assert!(verify_destinations(row, counts).is_ok());
    assert!(verify_destinations(row, [(6, 7), (3, 9), (0, 0)]).is_err());
    assert!(verify_destinations(row, [(6, 6), (3, 5), (0, 0)]).is_err());
    assert!(verify_destinations(row, [(5, 6), (3, 9), (0, 0)]).is_err());
    assert!(verify_destinations(&format!("{row} 0"), counts).is_err());
    assert!(verify_destinations(&row[..row.len() - 2], counts).is_err());
    assert!(verify_destinations(&format!("{} {row}", u64::MAX), counts).is_err());
}

#[test]
fn shared_outcomes_reconcile_rolled_ticks_and_idle_retries() {
    let mut rows = [0u64; 48];
    let check = |rows: &[u64]| {
        verify_shared(
            &rows
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(" "),
            [1, 1, 2, 4],
        )
    };
    for index in [1, 9, 20, 37, 45] {
        rows[index] = 1;
    }
    rows[28] = 3;
    assert!(check(&rows).is_ok());
    assert!(check(&rows[..47]).is_err());
    rows[28] = 2;
    assert!(check(&rows).is_err());
    rows[29] = 1;
    assert!(check(&rows).is_err());
    rows[28] = u64::MAX;
    rows[29] = 0;
    assert!(check(&rows).is_err());
}

#[test]
fn path_accounting_includes_retries_and_retained_ticks() {
    assert!(verify_paths("3 2 4 3 1 1", 9, 2, 2, 1).is_ok());
    assert!(verify_paths("3 0 0 6 0 0", 9, 2, 2, 1).is_ok());
    for row in [
        "3 2 1 3 1 1",
        "3 2 4 3 1 0",
        "3 2 4 3 0 0",
        "4 2 4 2 1 1",
        "3 0 1 6 0 0",
        "3 2 4 3 1",
        "18446744073709551615 2 4 7 1 1",
    ] {
        assert!(verify_paths(row, 9, 2, 2, 1).is_err());
    }
}

#[test]
fn decision_conservation() {
    assert!(verify_decisions("9 1 1 2 1 1", 2, 1).is_ok());
    for row in [
        "9 1 1 2 1",
        "10 1 1 2 1 1",
        "9 1 1 2 1 1 0",
        "2 18446744073709551615 0 0 0 0",
    ] {
        assert!(verify_decisions(row, 2, 1).is_err());
    }
}

#[test]
fn profile_rejects_unbalanced_payer() {
    let line = "CPU time: tasks were charged 40 us on the BSP and 60 us on 2 APs, at most 35 us on one, of 80 us elapsed; retired tasks held 100 us and their domains 100 us; a 10 ms PIT window measured 10000 us.";
    assert!(super::verify_cpu_time(line).is_ok());
    // D16: a balanced ledger can still contain overlapping claims.
    assert!(super::verify_cpu_time(&line.replace("of 80 us", "of 39 us")).is_err());
    assert!(super::verify_cpu_time(&line.replace("domains 100", "domains 99")).is_err());
}

fn verify_turns(line: &str, admissions: u64, total: u64, observed: bool) -> Result<u64> {
    let counts = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [first, second, repeated] = counts[..] else {
        return Err("incomplete BSP turn sample".into());
    };
    if first > admissions
        || second > first
        || (repeated > 0 && second == 0)
        || (!observed && repeated == 0)
        || first
            .checked_add(second)
            .and_then(|n| n.checked_add(repeated))
            != Some(total)
    {
        return Err(format!(
            "invalid BSP turns {line} across {admissions} admissions and {total} switches"
        )
        .into());
    }
    Ok(first)
}

#[test]
fn local_turns_require_a_second_switch_before_continuation() {
    assert!(verify_turns("2 1 8", 3, 11, false).is_ok());
    assert!(verify_turns("2 1 0", 3, 3, true).is_ok());
    for (line, total) in [
        ("4 1 1", 6),
        ("1 2 1", 4),
        ("2 0 1", 3),
        ("2 1 0", 3),
        ("2 1 1", 5),
        ("1 1", 2),
        ("1 1 18446744073709551615", 1),
    ] {
        assert!(verify_turns(line, 3, total, false).is_err());
    }
}

fn verify_offers(line: &str, admissions: u64, first: u64) -> Result<[u64; 3]> {
    let counts = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [offered, accepted, withdrawn] = counts[..] else {
        return Err("incomplete restart offer sample".into());
    };
    if accepted.checked_add(withdrawn) != Some(offered)
        || accepted == 0
        || accepted > first
        || first.checked_add(withdrawn).is_none_or(|n| n > admissions)
    {
        return Err(format!(
            "restart offers {line} disagree with {first} first turns in {admissions} admissions"
        )
        .into());
    }
    Ok([offered, accepted, withdrawn])
}

fn verify_last_returns(line: &str, totals: [u64; 3]) -> Result<()> {
    let last = verify_offers(line, totals[0], totals[1])?;
    if last[2] > totals[2] {
        return Err("last-return withdrawals exceeded all withdrawals".into());
    }
    Ok(())
}

#[test]
fn last_return_must_execute_and_reconcile_with_all_offers() {
    let all = [10, 8, 2];
    assert!(verify_last_returns("2 1 1", all).is_ok());
    for bad in ["3 1 1", "1 0 1", "9 9 0", "4 1 3", "0 0 0"] {
        assert!(verify_last_returns(bad, all).is_err());
    }
}

#[test]
fn restart_offers_have_exactly_one_outcome() {
    assert!(verify_offers("5 3 2", 7, 5).is_ok());
    assert!(verify_offers("4 4 0", 7, 5).is_ok());
    for row in [
        "4 4",
        "5 0 5",
        "5 3 1",
        "5 3 3",
        "6 6 0",
        "6 3 3",
        "0 1 18446744073709551615",
    ] {
        assert!(verify_offers(row, 7, 5).is_err());
    }
}

fn verify_bsp_queue(line: &str, total: u64, timers: u64) -> Result<()> {
    let counts = line
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [published, accepted, withdrawn, rotated, peer] = counts[..] else {
        return Err("incomplete BSP queue counters".into());
    };
    if accepted.checked_add(withdrawn) != Some(published)
        || accepted == 0
        || accepted > rotated
        || rotated > total
        || peer > timers
        || peer > rotated
    {
        return Err(format!("BSP queue imbalance {line}").into());
    }
    Ok(())
}

#[test]
fn bsp_queue_requires_conservation_and_real_turns() {
    assert!(verify_bsp_queue("4 3 1 10 2", 20, 3).is_ok());
    for row in [
        "4 3 1 10",
        "4 3 0 10 0",
        "4 0 4 0 0",
        "4 3 1 2 0",
        "4 3 1 21 0",
        "4 3 1 10 4",
        "0 1 18446744073709551615 2 1",
    ] {
        assert!(verify_bsp_queue(row, 20, 3).is_err());
    }
}

// Two turns per renewal, plus at least two more for every multiworker
// renewal. Use subtraction only after bounding the first term.
fn verify_renewals(all: u64, fifo: u64, total: u64) -> Result<()> {
    if fifo == 0 || fifo > all || all > total / 2 || fifo > total / 2 - all {
        return Err(format!(
            "unexpected service renewals {all} ({fifo} FIFO) for {total} switches"
        )
        .into());
    }
    Ok(())
}

#[test]
fn service_renewals_require_distinct_completed_rounds() {
    assert!(verify_renewals(3, 2, 10).is_ok());
    for (all, fifo, total) in [(3, 2, 9), (3, 0, 10), (2, 3, 10), (u64::MAX, 1, u64::MAX)] {
        assert!(verify_renewals(all, fifo, total).is_err());
    }
}

fn verify_payers(line: &str, progress: &str, yields: u64, timers: u64) -> Result<[u64; 3]> {
    let [y, t, priority] = payer_counts(line)?;
    let [elapsed, first, second] = payer_counts(progress)?;
    if y > yields
        || t > timers
        || priority > y.checked_add(t).ok_or("mixed switch overflow")?
        || !(1..=10_000_000_000).contains(&elapsed)
        || first == 0
        || second == 0
    {
        return Err(format!("invalid payer counts {line}, progress {progress}").into());
    }
    Ok([y, t, priority])
}

#[test]
fn both_payers_must_progress_and_switch_counts_are_subsets() {
    assert!(verify_payers("3 1 4", "100 55 43", 3, 2).is_ok());
    for line in ["3 1 5", "4 0 0", "0 3 0", "1 1"] {
        assert!(verify_payers(line, "100 55 43", 3, 2).is_err());
    }
    for progress in ["0 1 1", "10000000001 1 1", "10 1 0", "10 0 1"] {
        assert!(verify_payers("1 1 0", progress, 3, 2).is_err());
    }
}

fn payer_counts<const N: usize>(line: &str) -> Result<[u64; N]> {
    line.split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| format!("expected {N} payer counters").into())
}

// A few busy-retry calls can make a starved domain's total positive.
// Require at least a quantum of aggregate service during the full second.
fn verify_timer_tenants(trace: &str) -> Result<()> {
    let expected: [u64; 2] = payer_counts(crate::serial_value(trace, "Scale: timer CPU minima ")?)?;
    let mut actual = [u64::MAX; 2];
    for tenant in 2..22 {
        let ns =
            crate::serial_value(trace, &format!("Timer tenant {tenant} CPU "))?.parse::<u64>()?;
        if ns < nova_abi::time::AP_QUANTUM_US * 1000 {
            return Err(
                format!("timer tenant {tenant} received only {ns} ns in one second").into(),
            );
        }
        let class = usize::from(tenant >= 14);
        actual[class] = actual[class].min(ns);
    }
    if actual != expected {
        return Err(format!("timer charge minima {actual:?} disagree with {expected:?}").into());
    }
    Ok(())
}

#[test]
fn timer_tenants_reject_polling_only_progress_and_inconsistent_minima() {
    let mut trace = String::from("Scale: timer CPU minima 8000000 8000000\n");
    for tenant in 2..22 {
        trace.push_str(&format!("Timer tenant {tenant} CPU 8000000\n"));
    }
    assert!(verify_timer_tenants(&trace).is_ok());
    let starved = trace
        .replace("19 CPU 8000000", "19 CPU 798373")
        .replace("minima 8000000 8000000", "minima 8000000 798373");
    assert!(verify_timer_tenants(&starved).is_err());
    assert!(verify_timer_tenants(&trace.replace("minima 8", "minima 9")).is_err());
}

fn verify_pressure(
    line: &str,
    progress: &str,
    minimum: &str,
    yields: u64,
    timers: u64,
) -> Result<()> {
    let [y, t] = payer_counts(line)?;
    let [elapsed, a, b] = payer_counts(progress)?;
    let least = minimum
        .strip_suffix(" ns.")
        .ok_or("missing pressure unit")?
        .parse::<u64>()?;
    if y == 0
        || y > yields
        || t > timers
        || !(1..=10_000_000_000).contains(&elapsed)
        || a == 0
        || b == 0
        || least == 0
    {
        return Err(format!(
            "insufficient remote competition or stalled payer: {line}, {progress}, {minimum}"
        )
        .into());
    }
    Ok(())
}

#[test]
fn busy_aps_must_progress_alongside_local_dispatch() {
    assert!(verify_pressure("15 2", "100 40 48", "7 ns.", 15, 3).is_ok());
    for (counts, progress, minimum) in [
        ("0 0", "100 40 48", "7 ns."),
        ("15 4", "100 40 48", "7 ns."),
        ("15 2", "100 0 48", "7 ns."),
        ("15 2", "100 40 48", "0 ns."),
        ("15 2", "100 40 48", "7"),
        ("16 2", "100 40 48", "7 ns."),
    ] {
        assert!(verify_pressure(counts, progress, minimum, 15, 3).is_err());
    }
}

fn supervisor_turns(line: &str, yields: u64, timers: u64) -> Result<[u64; 2]> {
    let [peer_y, peer_t] = payer_counts(line)?;
    if peer_y == 0 || peer_t == 0 || peer_y > yields || peer_t > timers {
        return Err(format!("missing or excess worker-only dispatch: {line}").into());
    }
    Ok([yields - peer_y, timers - peer_t])
}

#[test]
fn worker_pairs_cannot_supply_supervisor_coverage() {
    assert_eq!(supervisor_turns("9 3", 10, 7).unwrap(), [1, 4]);
    for row in ["0 1", "1 0", "11 4", "1 8", "9 3 4"] {
        assert!(supervisor_turns(row, 10, 7).is_err());
    }
}

pub fn test_home_wake(disk: &Path) -> Result<()> {
    let command = crate::qemu_with_cpus(disk, 256, "none", 2)?;
    let mut guest = Guest::start_configured(command, disk, "home-wake", false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"run unobserved\r", 1)?;
    if !trace.contains("Home wake: 128 replies, peer progressed, baseline restored.")
        || !trace.contains("Tenants completed.")
        || trace.contains("FAILED")
    {
        return Err("home wake guest did not complete".into());
    }
    super::verify_cpu_time(&trace)?;
    let values = crate::serial_value(&trace, "AP mailbox wakes: ")?
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let &[published, direct, from_loop, recovered] = values.as_slice() else {
        return Err("invalid wake accounting".into());
    };
    if direct == 0 || published > 128 || published != direct + from_loop + recovered {
        return Err(format!("missing direct wake or inconsistent accounting {values:?}").into());
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}
