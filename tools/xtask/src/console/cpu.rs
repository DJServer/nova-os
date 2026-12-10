//! Milestone 123: run the resource-domain supervisor's CPU isolation
//! scenario from the boot console on 1, 4 and 16 vCPUs. A victim tenant
//! guaranteed seven tenths of one CPU per task runs one task in a
//! subdomain, two with more than one CPU, beside an adversary tenant that
//! spins eight tasks per CPU, at most 64, and must get its guarantee in
//! each period.

use std::{path::Path, time::Duration};

use super::Guest;
use crate::Result;

/// The victim's guarantee per task and the period, in microseconds.
const GUARANTEE: u64 = 70_000;
const PERIOD: u64 = 100_000;
/// The longest a CPU runs a task before it notices a period's start or an
/// entitled task: a BSP tick or an AP slice.
const SLICE: u64 = 10_000;

pub fn test(disk: &Path) -> Result<()> {
    for cpus in [1_u64, 4, 16] {
        let command = crate::qemu_with_cpus(disk, 128, "none", cpus as u32)?;
        let case = format!("cpu-isolation-{cpus}");
        let mut guest = Guest::start_configured(command, disk, &case, false)?;
        guest.deadline = std::time::Instant::now() + Duration::from_secs(240);
        guest.prompt(1)?;
        let trace = guest.command(b"run cpu\r", 1)?;
        let (used, elapsed, rival) = verify(&trace, cpus)
            .map_err(|error| format!("{cpus} CPUs: {error}. See {}", guest.log.display()))?;
        println!(
            "CPU isolation: on {cpus} CPUs a victim guaranteed {} ms per {} ms used {used} us of CPU time with {} tasks in {elapsed} us beside {} spinning tasks, which used {rival} us.",
            GUARANTEE * cpus.min(2) / 1000,
            PERIOD / 1000,
            cpus.min(2),
            spinners(cpus),
        );
        guest.send(b"halt\r")?;
        guest.exit(59)?;
    }
    Ok(())
}

/// The adversary's spinning tasks on `cpus` CPUs.
fn spinners(cpus: u64) -> u64 {
    (8 * cpus).min(64)
}

/// Return the victim's and the adversary's CPU time and the window, in
/// microseconds.
fn verify(trace: &str, cpus: u64) -> Result<(u64, u64, u64)> {
    if !trace.starts_with("run cpu\r\nStarting CPU isolation.\r\n")
        || !trace.ends_with("\r\nCPU isolation completed.\r\n")
        || trace.contains("FAILED")
        || trace.contains("User FAULT")
        || trace.contains("PANIC")
    {
        return Err("the CPU isolation scenario did not complete".into());
    }
    let numbers = super::domains::numbers_after(trace, "CPU: a victim guaranteed ")?;
    let workers = cpus.min(2);
    let guarantee = GUARANTEE * workers;
    let [
        promised,
        100,
        used,
        tasks,
        elapsed,
        spinning,
        reported,
        rival,
    ] = numbers[..]
    else {
        return Err(format!("unexpected CPU isolation line: {numbers:?}").into());
    };
    if reported != cpus
        || spinning != spinners(cpus)
        || tasks != workers
        || promised * 1000 != guarantee
    {
        return Err(format!(
            "the guest saw {reported} CPUs, guaranteed {promised} ms to {tasks} tasks and ran {spinning} spinners"
        )
        .into());
    }
    // Every full period gives the victim its guarantee. A period lasts at
    // most a period and a slice, so the window holds at least one full
    // period fewer than fit in it whole.
    let periods = elapsed / (PERIOD + SLICE);
    if periods < 4 || used < (periods - 1) * guarantee {
        return Err(
            format!("the victim used {used} us in {elapsed} us, under its guarantee").into(),
        );
    }
    // The tenants kept the CPUs busy. In probe builds one AP observes the
    // runtime instead of running tasks, so with more than one CPU the
    // victim and the adversary must have used half of the rest. With 16
    // vCPUs on a host with fewer cores, QEMU runs them about two thirds of
    // the time.
    let serving = if cpus == 1 { 1 } else { cpus - 1 };
    if 2 * (used + rival) < serving * elapsed {
        return Err(format!("the victim and the adversary used only {} us", used + rival).into());
    }
    let promoted = super::domains::numbers_after(trace, "CPU limits: ")?;
    let [_, 100, _, moved] = promoted[..] else {
        return Err(format!("unexpected CPU limits line: {promoted:?}").into());
    };
    if moved == 0 {
        return Err("no entitled task was moved ahead at a period's start".into());
    }
    Ok((used, elapsed, rival))
}
