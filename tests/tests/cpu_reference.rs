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

struct Model<const N: usize> {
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
