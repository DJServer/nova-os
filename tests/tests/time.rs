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

#[test]
fn last_slice_is_shared_across_siblings_and_reclaimed_after_cancel() {
    use nova_abi::time::{slice_budget, timer_ticks};
    let grant = |spent, held| {
        slice_budget(
            [(u64::MAX, 0, 0), (20_000, spent, held), (8_000, 0, 0)].into_iter(),
            4_000,
        )
    };
    assert_eq!(grant(15_000, 0), Some(4_000));
    assert_eq!(grant(15_000, 4_000), Some(1_000));
    assert_eq!(grant(15_000, 5_000), Some(0));
    assert_eq!(timer_ticks(1_000, 4_000, 250_000), 62_500);
    assert_eq!(timer_ticks(1, u64::MAX, 250_000), 1);
    // First CPU returns after spending only 500. Cancel the other offer.
    assert_eq!(grant(15_500, 1_000), Some(3_500));
    assert_eq!(grant(15_500, 0), Some(4_000));
    assert_eq!(grant(u64::MAX, u64::MAX), Some(0));
    // Outstanding work spans a rollover, with no carry-over of spent time.
    assert_eq!(grant(0, 19_000), Some(1_000));
    assert_eq!(slice_budget([(u64::MAX, 20, 0)].into_iter(), 4), None);
}

#[test]
fn concurrent_last_slice_claims_never_duplicate_escrow() {
    use nova_abi::time::slice_budget;
    use std::sync::{Barrier, Mutex};
    let outstanding = Mutex::new(0);
    let gate = Barrier::new(16);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                gate.wait();
                let mut held = outstanding.lock().unwrap();
                let grant = slice_budget([(10_000, 3_999, *held)].into_iter(), 4_000).unwrap();
                *held += grant;
            });
        }
    });
    assert_eq!(*outstanding.lock().unwrap(), 6_001);
}

#[test]
fn a_physical_tsc_frequency_survives_a_stopped_pit() {
    use nova_abi::time::{cpuid_hz, trusted_hz};
    assert_eq!(cpuid_hz((2, 216, 24_000_000), 2600), Some(2_592_000_000));
    // The crystal is not enumerated, as on early Skylake.
    assert_eq!(cpuid_hz((2, 216, 0), 2600), Some(2_600_000_000));
    assert_eq!(cpuid_hz((0, 0, 0), 0), None);
    let near = Some(2_601_000_000);
    let exact = Some(2_592_000_000);
    assert_eq!(trusted_hz(near, exact), near);
    assert_eq!(trusted_hz(Some(40_000), exact), exact);
    assert_eq!(trusted_hz(None, exact), exact);
    assert_eq!(trusted_hz(near, None), near);
    assert_eq!(trusted_hz(None, None), None);
}
