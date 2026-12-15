use nova_abi::time::{CALIBRATION_COUNTS, PIT_HZ, calibrated_hz, nanoseconds, pit_nanoseconds};

#[test]
fn calibration_scales_cycles_by_the_pit_clock() {
    // A 3 GHz counter over the calibration window.
    let counts = u64::from(CALIBRATION_COUNTS);
    let cycles = 3_000_000_000 * counts / PIT_HZ;
    let hz = calibrated_hz(cycles, counts).unwrap();
    assert!(hz.abs_diff(3_000_000_000) < 300_000, "{hz}");
    assert_eq!(calibrated_hz(PIT_HZ, PIT_HZ), Some(PIT_HZ));
    assert_eq!(calibrated_hz(0, counts), None);
    assert_eq!(calibrated_hz(cycles, 0), None);
    assert_eq!(calibrated_hz(u64::MAX, 1), None);
}

#[test]
fn cycles_convert_to_nanoseconds() {
    assert_eq!(nanoseconds(3_000_000_000, 3_000_000_000), 1_000_000_000);
    assert_eq!(nanoseconds(3, 3_000_000_000), 1);
    assert_eq!(nanoseconds(2, 3_000_000_000), 0);
    assert_eq!(nanoseconds(5, 0), 0);
    assert_eq!(nanoseconds(u64::MAX, 1), u64::MAX);
    let window = pit_nanoseconds(u64::from(CALIBRATION_COUNTS));
    assert!(window.abs_diff(10_000_000) < 1_000, "{window}");
}

#[test]
fn rollover_drains_parallel_charges_before_sampling_and_reset() {
    use nova_abi::time::PeriodGate;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };
    let gate = PeriodGate::<3>::new();
    let both = Barrier::new(3);
    let child = AtomicUsize::new(0);
    let parent = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for cpu in 0..2 {
            let g = &gate;
            let b = &both;
            let (c, p) = (&child, &parent);
            s.spawn(move || {
                g.charge(cpu, || {
                    c.fetch_add(1, Relaxed);
                    b.wait();
                    while !g.is_closing() {
                        std::thread::yield_now();
                    }
                    p.fetch_add(1, Relaxed);
                })
            });
        }
        both.wait();
        gate.close(|| {
            assert_eq!(child.swap(0, Relaxed), 2);
            assert_eq!(parent.swap(0, Relaxed), 2);
        });
    });
    gate.charge(2, || {
        child.fetch_add(1, Relaxed);
        parent.fetch_add(1, Relaxed);
    });
    assert_eq!((child.load(Relaxed), parent.load(Relaxed)), (1, 1));
}

#[test]
fn renewals_require_a_full_quantum_and_no_cap_on_the_path() {
    use nova_abi::time::{AP_QUANTUM_US, CPU_PERIOD_US, MAX_RENEWALS, renewable};
    let spare = (10, 6, u64::MAX);
    let empty = (0, 0, u64::MAX);
    let capped = (20, 0, 30);
    assert!(renewable([empty, spare].into_iter(), 4));
    assert!(!renewable([spare, capped].into_iter(), 4));
    assert!(!renewable([capped, spare].into_iter(), 4));
    assert!(!renewable([spare].into_iter(), 5));
    assert!(!renewable([(10, 11, u64::MAX)].into_iter(), 4));
    assert!(!renewable([].into_iter(), 4));
    assert!(!renewable([spare].into_iter(), 0));
    assert_eq!((u64::from(MAX_RENEWALS) + 1) * AP_QUANTUM_US, CPU_PERIOD_US);
}
