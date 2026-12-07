//! Milestone 094: run the resource-domain supervisor from the boot console
//! and check the domain tree, spawns into domains, cancellation at teardown,
//! stale capabilities and a tenant confined to its own domain.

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
            "Domains: root holds 2 domains and 1 task.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=0 task=1",
            "Domain create: id=4 parent=2 task=1",
            "Task spawn: id=2 executable=0 ",
            "Domain spawn: task=2 domain=4",
            "Task spawn: id=3 executable=0 ",
            "Domain spawn: task=3 domain=3",
            "Domains: tenant A holds 2 domains and 1 task.",
            "Task cancel: id=2",
            "Domain destroy: id=2 domains=2 tasks=1",
            "Domains: destroyed tenant A with 2 domains and 1 task.",
            "Domains: capabilities of tenant A are stale.",
            "Domain destroy: id=3 domains=1 tasks=0",
            "Domain create: id=2 parent=0 task=1",
            "Task spawn: id=4 executable=0 ",
            "Domain spawn: task=4 domain=2",
            "Task cancel: id=4",
            "Domain destroy: id=2 domains=1 tasks=1",
            "Domains: tenant C reused the freed resources.",
            "Domains: the root is permanent; only the system domain remains.",
        ],
    )?;
    in_order(
        trace,
        &[
            "Domain spawn: task=3 domain=3",
            "Domains: tenant B is confined to its domain.",
            "Task child: id=3 exited",
            "Domain destroy: id=3 domains=1 tasks=0",
        ],
    )?;
    // The tenant's subdomains come from its own domain, never the root.
    for line in trace.lines().filter(|line| line.contains("task=3")) {
        if line.starts_with("Domain create:") && !line.contains(" parent=3 ") {
            return Err(format!("the tenant created a domain outside its own: {line}").into());
        }
    }
    if trace.matches("Task cancel: ").count() != 2 {
        return Err("teardown cancelled the wrong number of tasks".into());
    }
    // The cancelled spinner's frames return, and tenant C takes them again.
    let cancelled = number_after(trace, "Task 2 reclaim: ", " frames=")?;
    let reused = number_after(trace, "Task spawn: id=4 executable=0 ", "reused=")?;
    if cancelled == 0 || reused < cancelled {
        return Err(format!("tenant C reused {reused} of {cancelled} reclaimed frames").into());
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
