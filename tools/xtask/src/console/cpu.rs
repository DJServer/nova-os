//! Milestone 123: run the resource-domain supervisor's CPU isolation
//! scenario from the boot console on 1, 4 and 16 vCPUs. A victim tenant
//! guaranteed seven tenths of one CPU per task runs one task in a
//! subdomain, two with more than one CPU, beside an adversary tenant that
//! spins eight tasks per CPU, at most 64, and must get its guarantee in
//! the measured interval. Milestone 124: a tenant with three times the CPU weight of
//! another, running half as many tasks, must get the larger share of the
//! time on 1 and 4 vCPUs. All topologies also check steady-state shares
//! in both directions. Milestone 125:
//! with two hardware threads per core, a tenant given a quarter of the
//! cores while another spins on every AP must hold every thread of its
//! cores, and no other domain's task may start on them.

use std::{path::Path, time::Duration};

use super::Guest;
use crate::Result;

/// The victim's guarantee per task and the period, in microseconds.
const GUARANTEE: u64 = 70_000;
const PERIOD: u64 = nova_abi::time::CPU_PERIOD_US;
/// Legacy aggregate test allowance. Delayed timers can exceed this.
const SLICE: u64 = 10_000;

pub fn test(disk: &Path) -> Result<()> {
    run(disk, false)
}

pub(super) fn run(disk: &Path, periods: bool) -> Result<()> {
    for cpus in [1_u64, 4, u64::from(crate::matrix_high())] {
        run_case(disk, periods, cpus, &format!("cpu-isolation-{cpus}"))?;
    }
    Ok(())
}

pub fn test_cpu_demand(disk: &Path) -> Result<()> {
    demand_cases(
        disk,
        "demand",
        &[1, 2, 4, u64::from(crate::matrix_high())],
        3,
    )
}

/// Extra topologies. The weight probe needs three workers per CPU and
/// caps its larger group at 64, so 32 is the largest comparable case.
pub fn test_cpu_topologies(disk: &Path) -> Result<()> {
    if crate::local_smp() {
        return demand_cases(disk, "scale", &[8], 1);
    }
    demand_cases(disk, "scale", &[8, 12, 24, 32], 1)
}

fn demand_cases(disk: &Path, label: &str, sizes: &[u64], rounds: usize) -> Result<()> {
    let mut failed = Vec::new();
    for round in 1..=rounds {
        for &cpus in sizes {
            let case = format!("{label}-{round}-{cpus}");
            println!("CPU demand start: {case}");
            if let Err(error) = measure(disk, true, cpus, &case, true) {
                eprintln!("CPU demand failed: {case}: {error}");
                failed.push(case);
            }
        }
    }
    if !failed.is_empty() {
        return Err(format!("CPU demand failures: {}", failed.join(", ")).into());
    }
    Ok(())
}

pub(super) fn run_case(disk: &Path, periods: bool, cpus: u64, case: &str) -> Result<()> {
    measure(disk, periods, cpus, case, false)
}

fn measure(disk: &Path, periods: bool, cpus: u64, case: &str, matched: bool) -> Result<()> {
    // Two hardware threads per core, where there is more than one CPU.
    let command = if cpus == 1 {
        crate::qemu_with_cpus(disk, 128, "none", 1)?
    } else {
        crate::qemu_with_threads(disk, 128, "none", cpus as u32, THREADS)?
    };
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(240);
    guest.prompt(1)?;
    // With two vCPUs an observer would consume the only worker AP.
    let control = matched && cpus == 2;
    let command: &[u8] = if control {
        b"run cpu unobserved\r"
    } else {
        b"run cpu\r"
    };
    let trace = guest.command(command, 1)?;
    // Capture the serial evidence and require a clean halt even when the
    // completed measurement later fails a timing or service requirement.
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    if control
        && (trace.contains("Runtime lock:")
            || !trace.contains("Starting CPU isolation without observer."))
    {
        return Err("invalid two-CPU demand control".into());
    }
    let available = cpus - u64::from(cpus > 1 && !control);
    if crate::serial_value(&trace, "CPU supply: ")?
        != format!("{} of {} us.", available * PERIOD, cpus * PERIOD)
    {
        return Err("advertised CPU supply includes a reserved observer or omits a worker".into());
    }
    if matched {
        if cpus > 1 && crate::serial_value(&trace, "AP renewals: ")?.parse::<u64>()? == 0 {
            return Err("no AP renewed a guaranteed task".into());
        }
        let workers = cpus.min(2);
        if crate::serial_value(&trace, "CPU demand: ")? != format!("{workers} sustained workers.") {
            return Err("incorrect sustained task count".into());
        }
    }
    if periods {
        super::periods::cpu(&trace, GUARANTEE * cpus.min(2))?;
    }
    let (used, elapsed, rival) = verify(&trace, cpus, control)
        .map_err(|error| format!("{cpus} CPUs: {error}. See {}", guest.log.display()))?;
    println!(
        "CPU isolation: on {cpus} CPUs a victim guaranteed {} ms per {} ms used {used} us of CPU time with {} tasks in {elapsed} us beside {} spinning tasks, which used {rival} us.",
        GUARANTEE * cpus.min(2) / 1000,
        PERIOD / 1000,
        cpus.min(2),
        spinners(cpus),
    );
    let (light, heavy, window) = verify_weights(&trace, cpus)
        .map_err(|error| format!("{cpus} CPUs: {error}. See {}", guest.log.display()))?;
    println!(
        "CPU weights: on {cpus} CPUs tenants weighted 100 and 300 used {light} us and {heavy} us in {window} us, a share of {}% for the heavier.",
        100 * heavy / (heavy + light).max(1),
    );
    match verify_sets(&trace, cpus)
        .map_err(|error| format!("{cpus} CPUs: {error}. See {}", guest.log.display()))?
    {
        None => println!("CPU sets: on {cpus} CPUs no core could be dedicated."),
        Some(sets) => println!(
            "CPU sets: on {cpus} CPUs a tenant held APIC IDs {:?}, used {} us with {} tasks in {} us beside {} spinning tasks, which used {} us; tasks started on its CPUs {} times and other domains' tasks 0 times.",
            sets.apic_ids,
            sets.used,
            sets.tasks,
            sets.window,
            spinners(cpus),
            sets.rival,
            sets.own_runs,
        ),
    }
    Ok(())
}

/// Hardware threads per core in the guests with more than one CPU.
const THREADS: u32 = 2;

/// What the CPU set phase measured.
struct Sets {
    apic_ids: Vec<u64>,
    used: u64,
    tasks: u64,
    window: u64,
    rival: u64,
    own_runs: u64,
}

/// Check the CPU set phase (ADR 0125). On a single physical core the set is refused. With
/// more, the owner was given a quarter of the cores twice, each time every
/// thread of its cores, its tasks ran on its CPUs only and no other task
/// started on them, and its tasks, one per core, ran at least half the
/// window each.
fn verify_sets(trace: &str, cpus: u64) -> Result<Option<Sets>> {
    if cpus <= 2 {
        if !trace.contains(&format!(
            "\nCPU: no core can be dedicated on {cpus} CPUs.\r\n"
        )) || !trace.contains("\nDomain configure refused: cpu set=1 status=")
        {
            return Err("a set was not refused on the BSP core".into());
        }
        return Ok(None);
    }
    let cores = cpus / 4;
    let threads = cores * u64::from(THREADS);
    let sets: Vec<Vec<u64>> = trace
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("Domain configure: id="))
        .filter_map(|line| line.split_once(" cpu set="))
        .map(|(_, set)| {
            set.split(|character: char| !character.is_ascii_digit())
                .filter(|word| !word.is_empty())
                .map(str::parse)
                .collect::<std::result::Result<Vec<u64>, _>>()
        })
        .collect::<std::result::Result<_, _>>()?;
    // Given, released, given again.
    let [given, released, again] = &sets[..] else {
        return Err(format!("unexpected CPU set lines: {sets:?}").into());
    };
    if released[..] != [0] || given != again {
        return Err(format!("the set changed between grants: {sets:?}").into());
    }
    let (count, apic_ids) = given.split_first().ok_or("an empty CPU set line")?;
    let mut apic_ids = apic_ids.to_vec();
    apic_ids.sort_unstable();
    // QEMU numbers the threads of core c as APIC IDs 2c and 2c + 1; the
    // BSP's core, APIC IDs 0 and 1, stays shared.
    let whole = apic_ids
        .chunks(THREADS as usize)
        .all(|core| core.len() == THREADS as usize && core[0] % 2 == 0 && core[1] == core[0] + 1);
    if *count != threads || apic_ids.len() as u64 != threads || !whole || apic_ids[0] < 2 {
        return Err(format!("the set is not {cores} whole cores off the BSP's: {given:?}").into());
    }
    let counts = super::domains::numbers_after(trace, "CPU sets: ")?;
    let [2, most, own_runs, foreign, escaped] = counts[..] else {
        return Err(format!("unexpected CPU sets line: {counts:?}").into());
    };
    if most != threads || own_runs == 0 || foreign != 0 || escaped != 0 {
        return Err(format!(
            "tasks started {own_runs} times on their own dedicated CPUs, ran {foreign} times on another's and {escaped} times outside their set"
        )
        .into());
    }
    let numbers = super::domains::numbers_after(trace, "CPU: a tenant with ")?;
    let [held, used, tasks, window, spinning, rival] = numbers[..] else {
        return Err(format!("unexpected CPU set summary: {numbers:?}").into());
    };
    if held != threads || tasks != cores || spinning != spinners(cpus) || 2 * used < tasks * window
    {
        return Err(format!(
            "the owner used {used} us with {tasks} tasks in {window} us, under half a CPU each"
        )
        .into());
    }
    Ok(Some(Sets {
        apic_ids,
        used,
        tasks,
        window,
        rival,
        own_runs,
    }))
}

/// The adversary's spinning tasks on `cpus` CPUs.
fn spinners(cpus: u64) -> u64 {
    (8 * cpus).min(64)
}

/// Return the victim's and the adversary's CPU time and the window, in
/// microseconds.
fn verify(trace: &str, cpus: u64, control: bool) -> Result<(u64, u64, u64)> {
    let banner = if control {
        "run cpu unobserved\r\nStarting CPU isolation without observer.\r\n"
    } else {
        "run cpu\r\nStarting CPU isolation.\r\n"
    };
    if !trace.starts_with(banner)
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
    // With 16 vCPUs on a host with fewer cores, three quarters of the
    // kernel lock's acquisitions wait, uncharged, and only three quarters
    // of the guarantee is required (ADR 0124).
    let required = if cpus <= 4 {
        (periods.max(1) - 1) * guarantee
    } else {
        3 * (periods.max(1) - 1) * guarantee / 4
    };
    if periods < 4 || used < required {
        return Err(
            format!("the victim used {used} us in {elapsed} us, under its guarantee").into(),
        );
    }
    // The tenants kept the CPUs busy. In probe builds one AP observes the
    // runtime instead of running tasks, so with more than one CPU the
    // victim and the adversary must have used half of the rest. With 16
    // vCPUs on a host with fewer cores, QEMU runs them about two thirds of
    // the time.
    let serving = cpus - u64::from(cpus > 1 && !control);
    if 2 * (used + rival) < serving * elapsed {
        return Err(format!("the victim and the adversary used only {} us", used + rival).into());
    }
    let promoted = super::domains::numbers_after(trace, "CPU limits: ")?;
    let [_, 100, _, moved] = promoted[..] else {
        return Err(format!("unexpected CPU limits line: {promoted:?}").into());
    };
    // With more CPUs the victim's tasks rarely wait in an ordinary queue
    // at a period's start: some CPU takes them first (ADR 0124).
    if moved == 0 && cpus == 1 {
        return Err("no entitled task was moved ahead at a period's start".into());
    }
    Ok((used, elapsed, rival))
}

/// Compare like-for-like runnable demand. Include the original fixed-work
/// launch-to-drain numbers separately so tail latency remains visible.
fn verify_weights(trace: &str, cpus: u64) -> Result<(u64, u64, u64)> {
    let (a, b, elapsed) = parse_weights(trace, cpus, "CPU fixed: tenants weighted ")?;
    if cpus <= 4 && 3 * u128::from(b) < 2 * (u128::from(a) + u128::from(b)) {
        return Err("fixed work below prior share threshold".into());
    }
    let forward = parse_weights(trace, cpus, "CPU: tenants weighted ")?;
    let reverse = super::domains::numbers_after(trace, "CPU reverse: ")?;
    let [first, second, window] = reverse[..] else {
        return Err("invalid reverse sample".into());
    };
    for (light, heavy, time) in [forward, (second, first, window)] {
        if !balanced(light, heavy, time) {
            return Err(format!(
                "weight regression on {cpus} CPUs: {light} vs {heavy} us in {time} us"
            )
            .into());
        }
    }
    println!(
        "CPU comparison: {cpus} CPUs fixed {a}/{b} in {elapsed} us, reversed {first}/{second} in {window} us."
    );
    Ok(forward)
}

// A 3:1 weight targets 75%, allowing the original 1/12 deviation
// symmetrically. Reject stalled competitors and truncated windows.
fn balanced(light: u64, heavy: u64, time: u64) -> bool {
    let sum = u128::from(light) + u128::from(heavy);
    let scaled = 6 * u128::from(heavy);
    sum * 2 >= u128::from(time) && time >= 2_000_000 && (4 * sum..=5 * sum).contains(&scaled)
}

fn parse_weights(trace: &str, cpus: u64, prefix: &str) -> Result<(u64, u64, u64)> {
    let numbers = super::domains::numbers_after(trace, prefix)?;
    let [100, 300, light, heavy, window, spinners, workers, reported] = numbers[..] else {
        return Err(format!("unexpected CPU weights line: {numbers:?}").into());
    };
    if reported != cpus || spinners != 2 * cpus || workers != cpus {
        return Err(format!(
            "the guest saw {reported} CPUs and ran {spinners} light and {workers} heavy tasks"
        )
        .into());
    }
    if light == 0 || heavy == 0 || window == 0 {
        return Err("missing CPU progress".into());
    }
    Ok((light, heavy, window))
}

#[test]
fn weighted_windows_reject_stalls_task_count_bias_and_unreversed_shares() {
    assert!(!balanced(1, 3, 2_000_000));
    assert!(balanced(500000, 1500000, 2000000));
    for (low, high) in [(0, 0), (0, 8), (2, 1), (3, 1), (1, 6), (u64::MAX, u64::MAX)] {
        assert!(!balanced(low, high, 2_000_000));
    }
    assert!(!balanced(1, 3, 1_999_999));
    let sample = "CPU fixed: tenants weighted 100 300 80 40 2000000 32 16 16\nCPU: tenants weighted 100 300 500000 1500000 2000000 32 16 16\nCPU reverse: 1500000 500000 2000000";
    assert!(verify_weights(sample, 16).is_ok());
    assert!(
        verify_weights(
            &sample.replace("reverse: 1500000 500000", "reverse: 500000 1500000"),
            16
        )
        .is_err()
    );
}
