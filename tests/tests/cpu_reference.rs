//! Independent, integer-time oracle. One unit is a microsecond.
//! Domain order breaks ties. Workers are interchangeable within a domain.
use nova_abi::time::CPU_PERIOD_US;

#[derive(Clone, Copy, Debug)]
struct Domain {
    guarantee: u64,
    limit: u64,
    weight: u64,
    ready: usize,
}

fn domain(guarantee: u64, limit: u64, ready: usize) -> Domain {
    Domain {
        guarantee,
        limit,
        weight: 1,
        ready,
    }
}

#[derive(Debug, Clone, Copy)]
enum Policy {
    GuaranteedFirst,
    LeastSlack,
}

struct Model<const N: usize> {
    policy: Policy,
    waiting: [u64; N],
    longest: [u64; N],
    domains: [Domain; N],
    cpus: usize,
    elapsed: u64,
    used: [u64; N],
    idle: u64,
    period: u64,
}

impl<const N: usize> Model<N> {
    fn new(cpus: usize, domains: [Domain; N]) -> Self {
        assert!(cpus > 0);
        for d in domains {
            assert!(d.weight > 0 && d.guarantee <= d.limit);
        }
        Self {
            policy: Policy::GuaranteedFirst,
            waiting: [0; N],
            longest: [0; N],
            domains,
            cpus,
            elapsed: 0,
            used: [0; N],
            idle: 0,
            period: CPU_PERIOD_US,
        }
    }

    fn advance(&mut self, duration: u64) {
        for _ in 0..duration {
            let mut assigned = [0; N];
            for _ in 0..self.cpus {
                let winner = (0..N)
                    .filter(|&i| {
                        assigned[i] < self.domains[i].ready && self.used[i] < self.domains[i].limit
                    })
                    .min_by(|&a, &b| {
                        let x = self.domains[a];
                        let y = self.domains[b];
                        // A common deadline cancels in the comparison.
                        // A domain cannot use more CPUs than ready workers.
                        let needed = |i: usize, d: Domain| {
                            d.guarantee
                                .saturating_sub(self.used[i])
                                .div_ceil(self.cpus.min(d.ready) as u64)
                        };
                        if matches!(self.policy, Policy::LeastSlack) {
                            let ordering = needed(b, y).cmp(&needed(a, x));
                            if !ordering.is_eq() {
                                return ordering;
                            }
                        }
                        let spare = |i: usize, d: Domain| {
                            u128::from(self.used[i].saturating_sub(d.guarantee))
                        };
                        (self.used[a] >= x.guarantee)
                            .cmp(&(self.used[b] >= y.guarantee))
                            .then_with(|| {
                                (spare(a, x) * u128::from(y.weight))
                                    .cmp(&(spare(b, y) * u128::from(x.weight)))
                            })
                    });
                if let Some(i) = winner {
                    self.used[i] += 1;
                    assigned[i] += 1;
                } else {
                    self.idle += 1;
                }
            }
            for (i, workers) in assigned.iter().enumerate() {
                self.waiting[i] = if *workers == 0
                    && self.domains[i].ready > 0
                    && self.used[i] < self.domains[i].limit
                {
                    self.waiting[i] + 1
                } else {
                    0
                };
                self.longest[i] = self.longest[i].max(self.waiting[i]);
            }
            self.elapsed += 1;
        }
        assert_eq!(
            self.used.iter().sum::<u64>() + self.idle,
            self.elapsed * self.cpus as u64
        );
        for (u, d) in self.used.iter().zip(self.domains) {
            assert!(*u <= d.limit);
        }
    }

    // Close only on an observed tick. No synthetic catch-up periods.
    fn tick(&mut self) -> Option<([u64; N], u64)> {
        if self.elapsed < self.period {
            return None;
        }
        let closed = (self.used, self.idle);
        self.elapsed = 0;
        self.used.fill(0);
        self.idle = 0;
        Some(closed)
    }
}

#[test]
fn arrival_sleep_wake_and_exhaustion() {
    let mut m = Model::new(2, [domain(4, 5, 0), domain(2, 6, 2)]);
    m.advance(1);
    assert_eq!(m.used, [0, 2]);
    m.domains[0].ready = 2;
    m.advance(1);
    assert_eq!(m.used, [2, 2]);
    m.domains[0].ready = 0;
    m.advance(1);
    assert_eq!(m.used, [2, 4]);
    m.domains[0].ready = 2;
    m.advance(3);
    assert_eq!((m.used, m.idle), ([5, 6], 1));
    assert_eq!(m.tick(), None);
}

#[test]
fn delayed_rollovers_do_not_mint_budget() {
    let mut m = Model::new(2, [domain(140_000, 140_000, 2)]);
    for duration in [100_000, 144_355, 162_402, 148_603, 201_000] {
        m.advance(duration);
        assert_eq!(m.tick(), Some(([140_000], 2 * duration - 140_000)));
        assert_eq!(m.tick(), None);
    }
}

#[test]
fn weights_apply_only_to_spare_capacity() {
    let mut m = Model::new(1, [domain(2, 100, 1), domain(2, 100, 1)]);
    m.domains[1].weight = 3;
    m.advance(4);
    assert_eq!(m.used, [2, 2]);
    m.advance(80);
    assert_eq!(m.used, [22, 62]);
}

#[test]
fn insufficient_parallelism_is_visible_at_every_topology() {
    for cpus in [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 64, 128, 256] {
        let mut m = Model::new(cpus, [domain(140, 140, 1)]);
        m.advance(100);
        assert_eq!(m.used, [100]);
        m.domains[0].ready = 2;
        m.advance(20);
        assert_eq!(m.used, [if cpus == 1 { 120 } else { 140 }]);
    }
}

#[test]
fn compare_feasible_parallel_and_serial_reservations() {
    // Two CPUs over ten units. One serial tenant, one two-worker tenant
    // and one unrestricted best-effort tenant. No cost for dispatch.
    let mut results = Vec::new();
    for policy in [Policy::GuaranteedFirst, Policy::LeastSlack] {
        let mut missed = 0;
        let mut deficit = 0;
        let mut worst_wait = 0;
        let mut cases = 0;
        for serial in 1..=10 {
            for parallel in 1..=20 - serial {
                for parallel_first in [false, true] {
                    let mut ds = [
                        domain(parallel, parallel, 2),
                        domain(serial, serial, 1),
                        domain(0, 20, 2),
                    ];
                    if !parallel_first {
                        ds.swap(0, 1);
                    }
                    let mut m = Model::new(2, ds);
                    m.policy = policy;
                    m.period = 10;
                    m.advance(10);
                    let short: u64 = ds
                        .iter()
                        .zip(m.used)
                        .map(|(d, u)| d.guarantee.saturating_sub(u))
                        .sum();
                    missed += u64::from(short > 0);
                    deficit += short;
                    worst_wait = worst_wait.max(m.longest[2]);
                    assert_eq!(m.idle, 0);
                    cases += 1;
                }
            }
        }
        println!(
            "{policy:?} cases={cases} missed={missed} deficit={deficit} longest_best_effort_wait={worst_wait}"
        );
        results.push((missed, deficit, worst_wait));
    }
    assert_eq!(results[0], (45, 95, 10));
    assert_eq!(results[1], (0, 0, 10));
}

#[test]
fn compare_policies_at_m164_and_m165_delayed_ticks() {
    for duration in [100_000, 144_355, 162_402, 148_603] {
        for policy in [Policy::GuaranteedFirst, Policy::LeastSlack] {
            // Two workers competing with 64 runnable ordinary threads.
            let mut m = Model::new(16, [domain(140_000, u64::MAX, 2), domain(0, u64::MAX, 64)]);
            m.policy = policy;
            m.advance(duration);
            assert_eq!(m.longest[1], 0);
            assert_eq!(m.tick(), Some(([2 * duration, 14 * duration], 0)));
        }
    }
}

#[test]
fn compare_bounded_bursts_without_borrowing_future_capacity() {
    // Four workers use one CPU in aggregate. Each four-period cycle
    // starts with a quiet period then three saturated ones beside a
    // second tenant with three guaranteed CPUs and a fifth shared CPU.
    for period in [5_000, 10_000, 20_000, 50_000, 100_000] {
        for burst in [0, period / 4] {
            let mut m = Model::new(
                5,
                [domain(period, period, 0), domain(3 * period, u64::MAX, 5)],
            );
            m.period = period;
            let mut credit = 0;
            let mut total = 0;
            let mut paused = Vec::new();
            let mut gaps = Vec::new();
            for round in 0..4 {
                m.domains[0].ready = if round == 0 { 0 } else { 4 };
                m.domains[0].limit = period + credit;
                let mut exhausted_at = None;
                let (mut gap, mut longest) = (0, 0);
                for step in 1..=period {
                    let before = m.used[0];
                    m.advance(1);
                    gap = if m.used[0] == before { gap + 1 } else { 0 };
                    longest = longest.max(gap);
                    if m.used[0] == period + credit && exhausted_at.is_none() {
                        exhausted_at = Some(step);
                    }
                }
                let ([used, neighbor], idle) = m.tick().unwrap();
                assert!(neighbor >= 3 * period);
                assert_eq!(idle, 0);
                total += used;
                assert!(total <= (round + 1) * period);
                credit = (period + credit - used).min(burst);
                if round != 0 {
                    gaps.push(longest);
                    paused.push(period - exhausted_at.unwrap());
                }
            }
            assert_eq!(total, 3 * period + burst);
            assert_eq!(paused[1..], [3 * period / 4; 2]);
            println!(
                "period_us={period} rollovers_per_s={} credit_us={burst} exhausted_wait_us={paused:?} longest_gap_us={gaps:?}",
                1_000_000 / period
            );
        }
    }
}
