//! Verify the weakest full scheduler period, including periods of zero service.
use crate::Result;

fn reports(trace: &str) -> Result<Vec<[u64; 6]>> {
    trace
        .lines()
        .filter_map(|line| line.strip_prefix("Periods: "))
        .map(|line| {
            let values = line
                .split_whitespace()
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let row: [u64; 6] = values.try_into().map_err(|_| "malformed period report")?;
            if row[0] < 5 || !(100_000..200_000).contains(&row[1]) {
                return Err(format!("incomplete period coverage {row:?}").into());
            }
            Ok(row)
        })
        .collect()
}

pub(super) fn cpu(trace: &str, guarantee: u64) -> Result<()> {
    let rows = reports(trace)?;
    let [[count, _, used, _, _, _]] = rows[..] else {
        return Err("expected one CPU window".into());
    };
    if count < 10 || used < guarantee {
        return Err(format!("CPU minimum {used} below {guarantee} or short run ({count})").into());
    }
    Ok(())
}

pub(super) fn disk(trace: &str, guarantee: [u64; 2]) -> Result<()> {
    let rows = reports(trace)?;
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
    assert!(cpu("Periods: 10 102000 69999 0 0 0", 70000).is_err());
    assert!(cpu("Periods: 9 102000 70000 0 0 0", 70000).is_err());
    assert!(cpu("Periods: 10 102000 70000 0 0 0", 70000).is_ok());
    let trace = [
        "v", "a", "v", "a", "v", "a", "c", "left", "right", "left", "right",
    ]
    .map(|w| format!("Period writer {w}\nPeriods: 6 110000 0 2 96 1024\n"))
    .concat();
    assert!(disk(&trace, [2, 64]).is_ok());
    assert!(disk(&trace.replace("1024", "512"), [2, 64]).is_err());
    assert!(disk(&trace.replace("2 96", "1 96"), [2, 64]).is_err());
}
