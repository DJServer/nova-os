//! Milestones 094 to 097: run the resource-domain supervisor from the boot
//! console and check the domain tree, spawns into domains, cancellation at
//! teardown, stale capabilities, a tenant confined to its own domain, the
//! frames charged to each domain, a victim's memory guarantee against an
//! adversary that takes every other frame, and the same for task slots and
//! domain table entries.

use std::path::Path;

use super::Guest;
use crate::Result;

pub fn test(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "domains")?;
    guest.prompt(1)?;
    // Each run starts from a fresh tree, so a second run repeats the first.
    for run in 1..=2 {
        let trace = guest.command(b"run domains\r", run)?;
        verify(&trace)
            .map_err(|error| format!("run {run}: {error}. See {}", guest.log.display()))?;
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn verify(trace: &str) -> Result<()> {
    if !trace.starts_with("run domains\r\nStarting domains.\r\n")
        || !trace.ends_with("\r\nDomains completed.\r\n")
        || trace.contains("FAILED")
        || trace.contains("User FAULT")
        || trace.contains("PANIC")
    {
        return Err("the domain supervisor did not complete".into());
    }
    // The supervisor's own steps happen in this order; the tenant task runs
    // beside them.
    in_order(
        trace,
        &[
            "Domains: root holds ",
            "Domains: root holds 2 domains and 1 task.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=0 task=1",
            "Domain create: id=4 parent=2 task=1",
            "Task spawn: id=2 executable=0 ",
            "Domain spawn: task=2 domain=4",
            "Task spawn: id=3 executable=0 ",
            "Domain spawn: task=3 domain=3",
            "Domains: tenant A holds 2 domains and 1 task.",
            "Domains: tenant A holds ",
            "Task cancel: id=2",
            "Domain destroy: id=2 domains=2 tasks=1",
            "Domains: destroyed tenant A with 2 domains and 1 task.",
            "Domains: capabilities of tenant A are stale.",
            "Domain destroy: id=3 domains=1 tasks=0",
            "Domain create: id=2 parent=0 task=1",
            "Task spawn: id=4 executable=0 ",
            "Domain spawn: task=4 domain=2",
            "Domains: tenant C grew to ",
            "Task cancel: id=4",
            "Domain destroy: id=2 domains=1 tasks=1",
            "Domains: tenant C reused the freed resources.",
            "Buffer create: ",
            "Domains: a 2-page buffer raised the root to ",
            "Buffer destroy: ",
            "Domains: the root is permanent; only the system domain remains.",
            "Domains: the tree holds at most 48 frames.",
            "Domain configure refused: frames guarantee=21 limit=20 status=12",
            "Domain configure: id=2 frames guarantee=20 limit=20",
            "Domain configure refused: frames guarantee=19 limit=48 status=40",
            "Domain configure refused: frames guarantee=0 limit=49 status=40",
            "Domains: the victim is guaranteed 20 frames; 18 remain to guarantee.",
            "Domain spawn: task=5 domain=3",
            "Domains: the adversary holds 18 frames; only the victim's guarantee is free.",
            "Domain spawn: task=6 domain=2",
            "Domains: the victim allocated its guarantee of 20 frames, then met its limit.",
            "Task child: id=6 exited",
            "Task cancel: id=5",
            "Domain destroy: id=3 domains=1 tasks=1 frames=18",
            "Domain destroy: id=2 domains=1 tasks=0 frames=0",
            "Domain configure: id=2 frames guarantee=38 limit=48",
            "Domains: teardown returned every guarantee.",
            "Domains: the tree holds at most 3 tasks and 6 domains.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=0 task=1",
            "Domain configure: id=2 tasks guarantee=1 limit=1",
            "Domain configure: id=2 domains guarantee=2 limit=2",
            "Domain configure: id=2 grants guarantee=0 limit=0",
            "Domain configure refused: tasks guarantee=2 limit=3 status=40",
            "Domains: the victim is guaranteed 1 task and 2 domains.",
            "Domain spawn: task=7 domain=3",
            "Domain create: id=4 parent=3 ",
            "Domain create: id=5 parent=3 ",
            "Domains: the adversary created 2 subdomains before the table refused.",
            "Task child: id=7 exited",
            "Domains: the adversary holds 2 subdomains; 2 domain entries stay free.",
            "Domain spawn: task=8 domain=3",
            "Buffer create: ",
            "Buffer grant: id=8 ",
            "Domain spawn: task=9 domain=2",
            "Domain create: id=6 parent=2 ",
            "Domain create: id=7 parent=2 ",
            "Domains: the victim created its 2 guaranteed subdomains, then met its limit.",
            "Task child: id=9 exited",
            "Domain spawn: task=10 domain=2",
            "Domains: the victim holds its task and 2 domains; its grant limit holds.",
            "Buffer release: id=8 ",
            "Task cancel: id=8",
            "Domain destroy: id=3 domains=3 tasks=1 ",
            "Task cancel: id=10",
            "Domain destroy: id=2 domains=3 tasks=1 ",
            "Buffer destroy: ",
            "Domains: teardown returned every task slot, domain entry and grant.",
            "Domains: root holds ",
        ],
    )?;
    // Only the victim's guaranteed entries stopped the adversary: no other
    // domain was created between its last subdomain and the victim's.
    let (_, objects) = trace
        .split_once("Domains: teardown returned every guarantee.")
        .ok_or("missing the object phase")?;
    if objects.contains("Domain create: id=6 parent=3 ") {
        return Err("the adversary took a domain entry the victim was guaranteed".into());
    }
    in_order(
        trace,
        &[
            "Domain spawn: task=3 domain=3",
            " frames guarantee=0 limit=1\n",
            "Domain configure refused: frames guarantee=1 limit=1 status=40",
            "Domains: tenant B is confined to its domain.",
            "Task child: id=3 exited",
            "Domain destroy: id=3 domains=1 tasks=0",
        ],
    )?;
    // The tenant's subdomains come from its own domain, never the root.
    let (tenant_b, _) = trace
        .split_once("Domain destroy: id=3 domains=1 tasks=0")
        .ok_or("missing tenant B's teardown")?;
    for line in tenant_b.lines().filter(|line| line.contains("task=3")) {
        if line.starts_with("Domain create:") && !line.contains(" parent=3 ") {
            return Err(format!("the tenant created a domain outside its own: {line}").into());
        }
    }
    // The adversary stops only when memory runs out, beside the supervisor.
    in_order(
        trace,
        &[
            "Domain spawn: task=5 domain=3",
            "Domains: the adversary grew 8 heap pages before memory ran out.",
            "Task cancel: id=5",
        ],
    )?;
    if trace.matches("Task cancel: ").count() != 5 {
        return Err("teardown cancelled the wrong number of tasks".into());
    }
    // The cancelled spinner's frames return, and tenant C takes them again.
    let cancelled = number_after(trace, "Task 2 reclaim: ", " frames=")?;
    let reused = number_after(trace, "Task spawn: id=4 executable=0 ", "reused=")?;
    if cancelled == 0 || reused < cancelled {
        return Err(format!("tenant C reused {reused} of {cancelled} reclaimed frames").into());
    }
    verify_frames(trace)
}

/// Each domain is charged exactly the frames its tasks and buffers hold, and
/// teardown returns all of them (ADR 0095).
fn verify_frames(trace: &str) -> Result<()> {
    let start = reported(trace, "Domains: root holds ", " frames.")?;
    let end = reported(trace, "Domains: root holds ", " frames again.")?;
    if start == 0 || end != start {
        return Err(
            format!("the root held {start} frames at the start and {end} at the end").into(),
        );
    }
    let tenant_a = reported(trace, "Domains: tenant A holds ", " frames.")?;
    let destroyed_a = number_after(trace, "Domain destroy: id=2 domains=2 ", "frames=")?;
    let reclaimed_a = number_after(trace, "Task 2 reclaim: ", " frames=")?;
    if tenant_a == 0 || destroyed_a != tenant_a || reclaimed_a != tenant_a {
        return Err(format!(
            "tenant A held {tenant_a} frames, its teardown {destroyed_a} and its task {reclaimed_a}"
        )
        .into());
    }
    let destroyed_b = number_after(trace, "Domain destroy: id=3 ", "frames=")?;
    if destroyed_b != 0 {
        return Err(format!("tenant B kept {destroyed_b} frames after its task exited").into());
    }
    let tenant_c = reported(trace, "Domains: tenant C grew to ", " frames.")?;
    let destroyed_c = number_after(trace, "Domain destroy: id=2 domains=1 tasks=1 ", "frames=")?;
    // Tenant C's task reuses the first child slot, whose reclaim line
    // names the slot, so read the last one before its cancellation.
    let (before_c, _) = trace
        .split_once("Task cancel: id=4")
        .ok_or("missing tenant C's cancellation")?;
    let reclaim_c = before_c
        .rfind("Task 2 reclaim: ")
        .ok_or("missing tenant C's reclaim")?;
    let reclaimed_c = number_after(&before_c[reclaim_c..], "Task 2 reclaim: ", " frames=")?;
    if tenant_c != tenant_a + 3 || destroyed_c != tenant_c || reclaimed_c != tenant_c {
        return Err(format!(
            "tenant C held {tenant_c} frames, its teardown {destroyed_c} and its task {reclaimed_c}"
        )
        .into());
    }
    let buffered = reported(
        trace,
        "Domains: a 2-page buffer raised the root to ",
        " frames.",
    )?;
    let returned = number_after(trace, "Buffer destroy: ", "frames=")?;
    if buffered != start + 2 || returned != 2 {
        return Err(format!(
            "the buffer raised the root to {buffered} of {start} frames and returned {returned}"
        )
        .into());
    }
    Ok(())
}

/// The number between `prefix` and `suffix` on the line that holds only
/// them and it.
fn reported(trace: &str, prefix: &str, suffix: &str) -> Result<u64> {
    trace
        .lines()
        .filter_map(|line| line.strip_prefix(prefix)?.strip_suffix(suffix))
        .find_map(|number| number.parse().ok())
        .ok_or_else(|| format!("missing {prefix:?}…{suffix:?}").into())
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
