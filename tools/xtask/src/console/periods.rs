//! Verify the weakest full scheduler period, including periods of zero service.
use crate::Result;

fn reports(trace: &str, guarantee: u64) -> Result<Vec<[u64; 6]>> {
    let cpu_window = guarantee != 0;
    trace
        .lines()
        .filter_map(|line| line.strip_prefix("Periods: "))
        .map(|line| {
            let values = line
                .split_whitespace()
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let [
                count,
                longest,
                cpu,
                requests,
                sectors,
                bytes,
                head,
                covered,
                tail,
                window,
                service,
            ]: [u64; 11] = values.try_into().map_err(|_| "malformed period report")?;
            let row = [count, longest, cpu, requests, sectors, bytes];
            // Reject missing time even if the nominal minimum looks healthy.
            if count < 5
                || !(100_000..=125_000).contains(&longest)
                || head > 125_000_000
                || tail > 125_000_000
                || head.checked_add(covered).and_then(|s| s.checked_add(tail)) != Some(window)
                || !(count.saturating_mul(99_999_999)..=count.saturating_mul(longest * 1000 + 999))
                    .contains(&covered)
                || window
                    != if cpu_window {
                        1_500_000_000
                    } else {
                        800_000_000
                    }
            {
                return Err(format!("incomplete period coverage {row:?}").into());
            }
            if cpu_window && u128::from(service) * 100_000_000
                < u128::from(guarantee) * u128::from(covered) {
                return Err(format!("CPU service {service} us over {covered} ns below {guarantee} us per 100 ms, minimum {cpu} us").into());
            }
            Ok(row)
        })
        .collect()
}

pub(super) fn cpu(trace: &str, guarantee: u64) -> Result<()> {
    let rows = reports(trace, guarantee)?;
    let mut lines = trace.lines().filter(|line| line.starts_with("Periods: "));
    if lines.next() != lines.next() {
        return Err("CPU parent and sole child differ".into());
    }
    let [[count, _, used, _, _, _], _] = rows[..] else {
        return Err("expected parent and child CPU windows".into());
    };
    if count < 10 || used < guarantee {
        return Err(format!("CPU minimum {used} below {guarantee} or short run ({count})").into());
    }
    Ok(())
}

pub(super) fn disk(trace: &str, guarantee: [u64; 2]) -> Result<()> {
    let rows = reports(trace, 0)?;
    // Alone, flood, competing pair, guaranteed pair, cap, two sibling pairs.
    let writers: Vec<_> = trace
        .lines()
        .filter_map(|line| line.strip_prefix("Period writer "))
        .collect();
    if writers
        != [
            "v", "a", "v", "a", "v", "a", "c", "left", "right", "left", "right",
        ]
        || rows.len() != writers.len()
    {
        return Err("missing or unordered writer periods".into());
    }
    for (i, &[_, _, _, requests, sectors, bytes]) in rows.iter().enumerate() {
        let [calls, blocks] = match i {
            4 => guarantee,
            7.. => [2, 64],
            _ => continue,
        };
        if requests < calls || sectors < blocks || bytes < calls.saturating_mul(512) {
            return Err(format!(
                "{} window {i} missed {calls} writes or {blocks} sectors: {:?}",
                writers[i], rows[i]
            )
            .into());
        }
    }
    Ok(())
}

#[test]
fn rejects_short_runs_and_incomplete_writes() {
    let ok = "Periods: 14 102000 70000 0 0 0 40000000 1428000000 32000000 1500000000 1010000";
    assert!(cpu(&format!("{ok}\n{ok}"), 70000).is_ok());
    assert!(
        cpu(
            &format!("{ok}\n{}", ok.replace("1010000", "1010001")),
            70000
        )
        .is_err()
    );
    for bad in [
        ok.replace("70000", "69999"),
        ok.replace("1010000", "980000"),
        ok.replace("1428000000", "1328000000"),
        ok.replace("102000", "190000"),
        ok.replace(
            "40000000 1428000000 32000000",
            "130000000 1350000000 20000000",
        ),
        ok.replace(
            "40000000 1428000000 32000000",
            "20000000 1350000000 130000000",
        ),
    ] {
        assert!(cpu(&format!("{bad}\n{bad}"), 70000).is_err());
    }
    let trace = [
        "v", "a", "v", "a", "v", "a", "c", "left", "right", "left", "right",
    ]
    .map(|w| {
        format!("Period writer {w}\nPeriods: 6 110000 0 2 96 1024 70000000 660000000 70000000 800000000 0\n")
    })
    .concat();
    assert!(disk(&trace, [2, 64]).is_ok());
    assert!(disk(&trace.replace("1024", "512"), [2, 64]).is_err());
    assert!(disk(&trace.replace("2 96", "1 96"), [2, 64]).is_err());
}

#[derive(Clone, Copy)]
enum Scenario {
    Cpu(u64),
    VirtualDisk,
    WallDisk,
}

pub fn test_delivery(disk: &std::path::Path) -> Result<()> {
    delivery_matrix(|scenario, case| match scenario {
        Scenario::Cpu(cpus) => super::cpu::run_case(disk, true, cpus, case),
        Scenario::VirtualDisk => super::io::run_case(disk, true, false, case),
        Scenario::WallDisk => super::io::run_case(disk, true, true, case),
    })
}

fn delivery_matrix(mut run: impl FnMut(Scenario, &str) -> Result<()>) -> Result<()> {
    use Scenario::*;
    let mut failures = Vec::new();
    for round in 1..=3 {
        for scenario in [VirtualDisk, WallDisk, Cpu(1), Cpu(4), Cpu(16)] {
            let label = match scenario {
                VirtualDisk => "virtual-disk".to_owned(),
                WallDisk => "wall-disk".to_owned(),
                Cpu(cpus) => format!("cpu-{cpus}"),
            };
            let case = format!("delivery-{round}-{label}");
            println!("Delivery start: {case}");
            match run(scenario, &case) {
                Ok(()) => println!("Delivery passed: {case}"),
                Err(error) => {
                    eprintln!("Delivery failed: {case}: {error}");
                    failures.push(case);
                }
            }
        }
    }
    if !failures.is_empty() {
        return Err(format!("delivery failures: {}", failures.join(", ")).into());
    }
    Ok(())
}

#[test]
fn delivery_keeps_early_failures_and_distinct_logs() {
    let mut logs = std::collections::BTreeSet::new();
    let result = delivery_matrix(|_, case| {
        assert!(logs.insert(case.to_owned()));
        if case == "delivery-1-wall-disk" || case == "delivery-2-cpu-16" {
            return Err("missed period".into());
        }
        Ok(())
    });
    assert_eq!(logs.len(), 15);
    assert!(logs.contains("delivery-3-cpu-16"));
    assert_eq!(
        result.unwrap_err().to_string(),
        "delivery failures: delivery-1-wall-disk, delivery-2-cpu-16"
    );
}
