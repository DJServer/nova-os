//! Bounded interleavings of two ordered event streams. See AR2.
fn schedules(a: &[u8], b: &[u8]) -> Vec<Vec<u8>> {
    if a.is_empty() || b.is_empty() {
        return vec![[a, b].concat()];
    }
    let mut all = Vec::new();
    for (first, second) in [(a, b), (b, a)] {
        for mut trace in schedules(&first[1..], second) {
            trace.insert(0, first[0]);
            all.push(trace);
        }
    }
    all
}

// First failing prefix, with a stable tie break. Every mutation must
// produce the archived witness and every legal trace must pass.
fn verify(a: &[u8], b: &[u8], witness: &str, run: impl Fn(&[u8], bool) -> Option<usize>) {
    let traces = schedules(a, b);
    let mut failures = vec![];
    for t in &traces {
        assert_eq!(run(t, false), None, "{:?}", String::from_utf8_lossy(t));
        if let Some(n) = run(t, true) {
            failures.push(&t[..n]);
        }
    }
    failures.sort_by_key(|t| (t.len(), *t));
    assert_eq!(failures.first().copied(), Some(witness.as_bytes()));
    println!("{} interleavings, shortest witness {witness}", traces.len());
}

#[test]
fn i1_accept_vs_withdraw() {
    verify(b"A", b"W", "AW", |t, broken| {
        let (mut offered, mut owners) = (true, 0_u8);
        for (i, &e) in t.iter().enumerate() {
            if offered || (broken && e == b'W') {
                owners |= if e == b'A' { 1 } else { 2 };
                offered = false;
            }
            if owners.count_ones() != 1 {
                return Some(i + 1);
            }
        }
        None
    });
}

#[test]
fn i2_flush_unpin_vs_retire() {
    verify(b"FU", b"R", "R", |t, broken| {
        let (mut mapped, mut pinned, mut dying) = (true, true, false);
        for (i, &e) in t.iter().enumerate() {
            match e {
                b'F' => mapped = false,
                b'U' => pinned = false,
                _ => dying = true,
            }
            let recycled = dying && (broken || !pinned);
            if recycled && (mapped || pinned) {
                return Some(i + 1);
            }
        }
        None
    });
}

#[test]
fn i3_reserved_ticket_vs_recall() {
    // Holder cannot unlock until departure if it requested recall.
    verify(b"QT", b"RH", "QRHT", |t, broken| {
        let (mut reserved, mut recalled, mut polling, mut holder_waiting) =
            (false, false, false, false);
        let (mut departed, mut unlocked, mut settled) = (false, false, 0);
        for &e in t {
            match e {
                b'Q' => reserved = !recalled,
                b'T' => polling = true,
                b'R' => recalled = true,
                _ => holder_waiting = true,
            }
            // The AP continues polling even when the holder requests
            // recall after its first check. A pending ticket survives departure.
            if polling && recalled && !(broken && reserved) {
                departed = true;
            }
            if holder_waiting && departed {
                unlocked = true;
            }
            if unlocked && reserved && settled == 0 {
                settled += 1;
            }
        }
        (!unlocked || settled != usize::from(reserved)).then_some(t.len())
    });
}

#[test]
fn i4_publish_recheck_vs_enqueue() {
    verify(b"PH", b"E", "EPH", |t, broken| {
        let (mut idle, mut queued, mut asleep, mut irq) = (false, false, false, false);
        for (i, &e) in t.iter().enumerate() {
            match e {
                b'P' => idle = true,
                b'E' => {
                    queued = true;
                    irq = idle
                }
                _ => asleep = broken || !queued,
            }
            if queued && asleep && !irq {
                return Some(i + 1);
            }
        }
        None
    });
}

#[test]
fn i5_sibling_last_slice_and_rollover() {
    // Parent has one unit. Both children have two. A spends, B cancels.
    for roll in 0..=4 {
        verify(b"AS", b"BC", "AB", |t, broken| {
            let (mut used, mut held, mut granted, mut spent, mut refunded) = (0, 0, 0, 0, 0);
            let mut lease = [0_u64; 2];
            for (i, &e) in t.iter().enumerate() {
                if i == roll {
                    used = 0;
                }
                let id = usize::from(matches!(e, b'B' | b'C'));
                if matches!(e, b'A' | b'B') {
                    let path = [(1, used, if broken { 0 } else { held }), (2, 0, 0)];
                    let n = nova_abi::time::slice_budget(path.into_iter(), 1).unwrap();
                    lease[id] = n;
                    held += n;
                    granted += n;
                } else {
                    let n = std::mem::take(&mut lease[id]);
                    held -= n;
                    if id == 0 {
                        spent += n;
                        used += n;
                    } else {
                        refunded += n;
                    }
                }
                if used + held > 1
                    || held != lease.iter().sum::<u64>()
                    || granted != spent + refunded + held
                {
                    return Some(i + 1);
                }
            }
            None
        });
    }
}

#[test]
fn i6_wait_close_reuse_vs_send() {
    verify(b"W", b"CN", "CNW", |t, broken| {
        let (mut live, mut generation, mut waiter, mut replies) = (true, 1, false, 0);
        for (i, &e) in t.iter().enumerate() {
            match e {
                b'W' => {
                    if live && (broken || generation == 1) {
                        waiter = true
                    } else {
                        replies += 1
                    }
                }
                b'C' => {
                    live = false;
                    if waiter {
                        waiter = false;
                        replies += 1
                    }
                }
                _ => {
                    generation += 1;
                    live = true
                }
            }
            if waiter && generation != 1 || replies > 1 {
                return Some(i + 1);
            }
        }
        (replies != 1).then_some(t.len())
    });
    verify(b"WC", b"S", "WSC", |t, broken| {
        let (mut waiting, mut word, mut terminal, mut closed) = (false, false, 0, false);
        for (i, &e) in t.iter().enumerate() {
            match e {
                b'W' => {
                    if word {
                        word = false;
                        terminal += 1
                    } else {
                        waiting = true
                    }
                }
                b'S' => {
                    if waiting {
                        terminal += 1;
                        waiting = broken
                    } else if !closed {
                        word = true
                    }
                }
                _ => {
                    closed = true;
                    if waiting {
                        waiting = false;
                        terminal += 1
                    }
                }
            }
            if terminal > 1 {
                return Some(i + 1);
            }
        }
        (terminal != 1 || word || waiting).then_some(t.len())
    });
}

#[test]
fn i1_ap_restart_vs_detached_bsp_turns() {
    // AP publishes a restart on the BSP queue. A local decision racing
    // publication may finish, but the next decision must see the restart.
    verify(b"CC", b"P", "PC", |trace, broken| {
        let ready = nova_abi::smp::CpuQueues::<3>::new();
        let mut published = false;
        let mut served = false;
        for (i, &event) in trace.iter().enumerate() {
            if event == b'P' {
                ready.push(0, 2);
                published = true;
                continue;
            }
            let pending = if broken {
                ready.queued_cpus().iter().any(|cpu| cpu != 0)
            } else {
                ready.has_work()
            };
            if pending {
                assert_eq!(ready.pop(0), Some(2));
                assert!(!served);
                served = true;
            } else if published && !served {
                return Some(i + 1);
            }
        }
        assert_eq!(ready.pop(0), (!served).then_some(2));
        assert!(!ready.has_work());
        None
    });
}

#[test]
fn i1_restart_offer_vs_withdraw_and_lend() {
    // Start after a consumed AP loan was published under PAIR. The BSP
    // can accept (A) before or after the shared writer withdraws (W).
    // A later placement (L) cannot lend a pending restart to an AP.
    verify(b"A", b"WL", "WL", |trace, broken| {
        let mut offered = true;
        let mut accepted = false;
        let mut restart = true;
        let ready = nova_abi::smp::CpuQueues::<2>::new();
        for (i, &event) in trace.iter().enumerate() {
            match event {
                b'A' if offered => {
                    accepted = true;
                    offered = false;
                }
                b'W' => {
                    offered = false;
                    if accepted || broken {
                        restart = false;
                    }
                    // The other member waits when the worker owns the BSP.
                    ready.push(0, usize::from(accepted));
                }
                b'L' if !restart && ready.queue_of(0).is_some() => return Some(i + 1),
                _ => {}
            }
        }
        assert_eq!(ready.pop(0), Some(usize::from(accepted)));
        assert!(!ready.has_work());
        None
    });
}

#[test]
fn i8_remote_pressure_cannot_hide_owner_arrival() {
    use nova_abi::smp::{ApPlacement, CpuQueues};
    // Two successive decisions on CPU 1 race publication to its queue
    // while CPU 2 already has work. No relay credit remains. Misclassifying
    // the combined mask as remote would bypass the new arrival indefinitely.
    verify(b"DD", b"P", "PD", |trace, broken| {
        let shared = CpuQueues::<3>::new();
        shared.push(2, 2);
        let mut waiting = false;
        for (i, event) in trace.iter().enumerate() {
            if *event == b'P' {
                shared.push(1, 1);
                waiting = true;
                continue;
            }
            let pressure = if broken {
                ApPlacement::Remote(nova_abi::smp::CpuMask::only(2))
            } else {
                ApPlacement::classify(1, shared.queued_cpus(), |m| m)
            };
            if pressure.local_turn(false, false, || false) {
                if waiting {
                    return Some(i + 1);
                }
            } else {
                assert_eq!(shared.pop(1), Some(1));
                waiting = false;
            }
        }
        assert_eq!(shared.pop(1), waiting.then_some(1));
        assert_eq!(shared.pop(2), Some(2));
        None
    });
}

#[test]
fn i1_i6_parked_wake_has_one_destination() {
    use nova_abi::smp::{CpuMask, CpuQueues, ORDINARY_WINDOW, accepts_local_wake};

    // Sender publishes and may then recall the receiver. Two local
    // selections race this sequence. Slot 0 is an unrelated local task.
    // The broken publisher also puts the receiver on shared placement.
    verify(b"PR", b"DD", "P", |trace, broken| {
        let local = CpuQueues::<2>::new();
        let shared = CpuQueues::<2>::new();
        local.push(1, 0);
        let mut published = false;
        let mut taken = 0;
        let mut recovered = 0;
        let mut victim = 0;
        for (i, event) in trace.iter().enumerate() {
            match event {
                b'P' => {
                    assert!(accepts_local_wake(
                        1,
                        1,
                        shared.queued_cpus(),
                        CpuMask::EMPTY,
                        false
                    ));
                    local.push(1, 1);
                    published = true;
                    if broken {
                        shared.push(1, 1);
                    }
                }
                b'R' => recovered += usize::from(local.remove(1).is_some()),
                b'D' => match local.pop_best(1, ORDINARY_WINDOW, |_, _| false, |_| false) {
                    Some(0) => {
                        victim += 1;
                        local.push(1, 0);
                    }
                    Some(1) => taken += 1,
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            }
            let queued = usize::from(local.queue_of(1).is_some())
                + usize::from(shared.queue_of(1).is_some());
            if queued + taken + recovered != usize::from(published) {
                return Some(i + 1);
            }
        }
        assert!(victim > 0);
        assert_eq!(taken + recovered, 1);
        assert_eq!(local.remove(0), Some(1));
        shared.push(2, 1);
        assert_eq!(local.remove(1), None);
        assert_eq!(shared.pop(2), Some(1));
        None
    });
}

#[test]
fn i6_wait_registration_and_root_departure_share_a_commit() {
    // R registers the wait, P releases the root and parks, A is the
    // competing answer, X cancels the old identity after delivery.
    // An answer before R deposits a pending word. An answer between
    // R and P must wait for the lifecycle owner to release the guard.
    verify(b"RP", b"AX", "RA", |events, broken| {
        let (mut registered, mut parked, mut running) = (false, false, true);
        let (mut sent, mut cancelled, mut delivered) = (false, false, 0);
        let mut received_pending = false;
        for (i, &event) in events.iter().enumerate() {
            match event {
                b'R' if !cancelled => {
                    if sent {
                        received_pending = true;
                        delivered += 1;
                    } else {
                        registered = true;
                    }
                }
                b'P' if registered => {
                    running = false;
                    parked = true;
                }
                b'A' => sent = true,
                b'X' => cancelled = true,
                _ => {}
            }
            // Between registration and root departure both A and the
            // subsequent X are requests blocked behind the same owner.
            if registered && running && !broken {
                continue;
            }
            if sent && registered {
                if !parked || running {
                    return Some(i + 1);
                }
                delivered += 1;
                registered = false;
                parked = false;
            }
            if cancelled {
                running = false;
            }
        }
        let expected = usize::from(!events.starts_with(b"AX"));
        let immediate = events.starts_with(b"AR");
        (running || registered || parked || delivered != expected || received_pending != immediate)
            .then_some(events.len())
    });
}
