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
            if longest > 125_000 {
                let detail = if cpu_window {
                    format!(", CPU minimum {cpu} us against {guarantee} us")
                } else {
                    format!(", minimum {requests} requests, {sectors} sectors, {bytes} bytes")
                };
                return Err(format!("longest period {longest} us exceeds 125000 us{detail}").into());
            }
            // Reject missing time even if the nominal minimum looks healthy.
            if count < 5
                || longest < 100_000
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
                return Err(format!("incomplete period coverage {row:?}: head={head} covered={covered} tail={tail} window={window} ns").into());
            }
            // At least one complete period had the reported maximum duration.
            let shortest_total = u128::from(count - 1) * 99_999_999
                + u128::from(longest) * 1000;
            if u128::from(covered) < shortest_total {
                return Err("longest period cannot fit covered time".into());
            }
            if cpu_window && u128::from(service) < u128::from(cpu) * u128::from(count) {
                return Err("CPU total contradicts reported minimum".into());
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
    if guarantee == 0 {
        return Err("CPU probe requires positive demand".into());
    }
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
    delivery_matrix(
        u64::from(crate::matrix_high()),
        |scenario, case| match scenario {
            Scenario::Cpu(cpus) => super::cpu::run_case(disk, true, cpus, case),
            Scenario::VirtualDisk => super::io::run_case(disk, true, false, case),
            Scenario::WallDisk => super::io::run_case(disk, true, true, case),
        },
    )
}

fn delivery_matrix(high: u64, mut run: impl FnMut(Scenario, &str) -> Result<()>) -> Result<()> {
    use Scenario::*;
    let mut failures = Vec::new();
    for round in 1..=3 {
        for scenario in [VirtualDisk, WallDisk, Cpu(1), Cpu(4), Cpu(high)] {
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
    let result = delivery_matrix(16, |_, case| {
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

#[test]
fn cpu_period_contract_boundaries() {
    let check = |row: &str| cpu(&format!("Periods: {row}\nPeriods: {row}"), 70_000);
    let exact = "12 125000 70000 0 0 0 0 1500000000 0 1500000000 1050000";
    check(exact).unwrap();
    for invalid in [
        exact.replace("125000", "125001"),
        exact.replace("1050000", "1049999"),
        exact.replace("70000", "69999"),
        exact.replace("70000", "87501"),
        exact.replace("70000", &u64::MAX.to_string()),
        "14 125000 70000 0 0 0 0 1400000000 100000000 1500000000 980000".into(),
    ] {
        assert!(check(&invalid).is_err(), "{invalid}");
    }
}

// M176, demand-2-16. Even a valid service minimum cannot cover a late start.
#[test]
fn late_window_edge_reports_the_missing_interval() {
    let row = "Periods: 13 103964 144856 0 0 0 159302772 1316334702 24362526 1500000000 2258508";
    let error = cpu(&format!("{row}\n{row}"), 140_000)
        .unwrap_err()
        .to_string();
    assert!(error.contains("head=159302772"));
    assert!(error.contains("tail=24362526"));
}

// M165, demand-1-16 and demand-3-16. Both aggregate rates passed.
#[test]
fn sustained_average_cannot_hide_a_missed_period() {
    for row in [
        "Periods: 13 112262 97191 0 0 0 94849820 1348747402 56402778 1500000000 2150740",
        "Periods: 14 107478 71053 0 0 0 63280729 1421586941 15132330 1500000000 2310955",
    ] {
        let trace = format!("{row}\n{row}");
        let rows = reports(&trace, 140_000).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0][0] >= 10);
        assert!(cpu(&trace, 140_000).is_err());
    }
}

#[test]
fn late_period_does_not_hide_zero_service() {
    let row = "Periods: 12 176187 0 0 0 0 3594635 1483472999 12932366 1500000000 1164241";
    let error = cpu(&format!("{row}\n{row}"), 140_000)
        .unwrap_err()
        .to_string();
    assert!(error.contains("176187 us exceeds 125000 us"));
    assert!(error.contains("CPU minimum 0 us against 140000 us"));
}
