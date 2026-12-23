use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nova_abi::{
    ipc,
    smp::{
        ApCall, AtomicCpuMask, Channel, ChannelCall, ConsoleLine, CpuMask, CpuQueues, IdleSet,
        MAX_CPUS, Mailbox, Residency, RunQueue, SpinLock, USER_CALLS_TEXT, USER_CALLS_TEXT_WORD,
        ap_call, choose_cores, user_protection_read,
    },
    user,
};

#[test]
fn a_pending_request_cannot_be_replaced() {
    let mailbox = Mailbox::new();
    assert_eq!(mailbox.pending(), None);
    assert_eq!(mailbox.response(0), None);
    let generation = mailbox.submit(0x1234).unwrap();
    assert_eq!(mailbox.submit(0x5678), None);
    assert_eq!(mailbox.pending(), Some((generation, 0x1234)));
    assert_eq!(mailbox.response(generation), None);
    assert!(mailbox.complete(generation, 0xbeef));
    assert_eq!(mailbox.pending(), None);
    assert_eq!(mailbox.response(generation), Some(0xbeef));
}

#[test]
fn a_stale_or_duplicate_acknowledgement_cannot_complete_another_request() {
    let mailbox = Mailbox::new();
    let first = mailbox.submit(1).unwrap();
    assert!(mailbox.complete(first, 10));
    assert!(!mailbox.complete(first, 11));
    assert_eq!(mailbox.response(first), Some(10));
    let second = mailbox.submit(2).unwrap();
    assert!(!mailbox.complete(first, 20));
    assert_eq!(mailbox.response(second), None);
    assert_eq!(mailbox.pending(), Some((second, 2)));
    assert!(mailbox.complete(second, 21));
    assert_eq!(mailbox.response(first), None);
    assert_eq!(mailbox.response(second), Some(21));
}

#[test]
fn every_cpu_slot_can_pin_and_prevent_retirement() {
    let root = Residency::new();
    assert_eq!(MAX_CPUS, 256);
    for cpu in 0..MAX_CPUS {
        assert!(root.pin(cpu));
    }
    assert_eq!(root.cpus().count(), MAX_CPUS);
    assert!(root.cpus().iter().eq(0..MAX_CPUS));
    assert!(!root.pin(0));
    assert!(!root.pin(MAX_CPUS));
    assert!(!root.unpin(usize::MAX));
    assert!(root.edit().is_none());
    assert!(!root.retire());
    for cpu in 0..MAX_CPUS {
        assert!(root.unpin(cpu));
    }
    assert!(!root.unpin(0));
    assert!(root.cpus().is_empty());
    assert!(root.retire());
    assert!(root.is_retired());
    assert!(!root.pin(0));
    assert!(root.edit().is_none());
}

#[test]
fn an_exclusive_edit_blocks_new_pins_until_it_finishes() {
    let root = Residency::new();
    assert!(root.pin(35));
    assert!(!root.pin(35));
    assert!(root.edit().is_none());
    assert!(root.unpin(35));
    {
        let _edit = root.edit().unwrap();
        assert!(!root.pin(35));
        assert!(root.edit().is_none());
        assert!(!root.retire());
    }
    assert!(root.pin(35));
    assert!(root.unpin(35));
    assert!(root.retire());
}

#[test]
fn concurrent_cpu_pins_keep_the_root_live() {
    use std::{sync::Barrier, thread};

    let root = Residency::new();
    let entered = Barrier::new(3);
    let leave = Barrier::new(3);
    thread::scope(|scope| {
        for cpu in [0, 255] {
            let (root, entered, leave) = (&root, &entered, &leave);
            scope.spawn(move || {
                let pinned = root.pin(cpu);
                entered.wait();
                leave.wait();
                assert!(pinned);
                assert!(root.unpin(cpu));
            });
        }
        entered.wait();
        let cpus = root.cpus();
        let edit_blocked = root.edit().is_none();
        let retire_blocked = !root.retire();
        leave.wait();
        assert_eq!(cpus, CpuMask::only(0) | CpuMask::only(255));
        assert!(edit_blocked);
        assert!(retire_blocked);
    });
    assert!(root.cpus().is_empty());
    assert!(root.retire());
}

#[test]
fn execution_ownership_survives_temporary_unpin_and_heap_edits() {
    let root = Residency::new();
    assert!(!root.claim_execution(MAX_CPUS));
    assert!(root.claim_execution(0));
    assert!(!root.claim_execution(0));
    assert!(!root.release_execution(MAX_CPUS));
    assert!(!root.release_execution(1));
    assert!(root.pin(0));
    assert!(root.unpin(0));
    assert!(root.cpus().is_empty());
    assert_eq!(root.execution_cpu(), Some(0));
    assert!(!root.retire());
    {
        let _edit = root.edit().unwrap();
        assert!(!root.pin(0));
        assert!(!root.claim_execution(255));
        assert!(!root.retire());
    }
    assert_eq!(root.execution_cpu(), Some(0));
    assert!(root.release_execution(0));
    assert!(root.claim_execution(255));
    assert_eq!(root.execution_cpu(), Some(255));
    assert!(!root.release_execution(0));
    assert!(root.release_execution(255));
    assert!(root.retire());
    assert!(!root.claim_execution(0));
    assert_eq!(root.execution_cpu(), None);
}

#[test]
fn concurrent_dispatchers_can_claim_a_task_only_once() {
    use std::{sync::Barrier, thread};

    let root = Residency::new();
    let start = Barrier::new(3);
    let attempted = Barrier::new(3);
    thread::scope(|scope| {
        let claim = |cpu| {
            let (root, start, attempted) = (&root, &start, &attempted);
            scope.spawn(move || {
                start.wait();
                let owned = root.claim_execution(cpu);
                attempted.wait();
                owned
            })
        };
        let bsp = claim(0);
        let ap = claim(255);
        start.wait();
        attempted.wait();
        let bsp_claimed = bsp.join().unwrap();
        let ap_claimed = ap.join().unwrap();
        assert_ne!(bsp_claimed, ap_claimed);
        let owner = if bsp_claimed { 0 } else { 255 };
        assert_eq!(root.execution_cpu(), Some(owner));
        assert!(!root.retire());
        assert!(root.release_execution(owner));
    });
    assert!(root.retire());
}

#[test]
fn user_reads_of_supervisor_pages_are_recognized() {
    // Present, user-mode read: a ring-three access to a supervisor mapping.
    assert!(user_protection_read(0b101));
    for error in [
        0b100,   // Not present.
        0b001,   // Supervisor access.
        0b111,   // Write.
        0b1101,  // Reserved-bit violation.
        0b10101, // Instruction fetch.
    ] {
        assert!(!user_protection_read(error), "{error:#b}");
    }
    // Protection-key and other high bits do not change the classification.
    assert!(user_protection_read(0b101 | 1 << 5));
}

#[test]
fn the_run_queue_is_a_bounded_fifo() {
    let queue = RunQueue::<3>::new();
    assert!(queue.is_empty());
    assert_eq!(queue.pop(), None);
    for round in 0..4_u8 {
        assert!(queue.push(round));
        assert!(queue.push(round + 10));
        assert!(queue.push(round + 20));
        assert!(!queue.push(99), "a full queue accepted a task");
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.pop(), Some(round));
        assert!(queue.push(round + 30));
        assert_eq!(queue.pop(), Some(round + 10));
        assert_eq!(queue.pop(), Some(round + 20));
        assert_eq!(queue.pop(), Some(round + 30));
        assert_eq!(queue.pop(), None);
    }
}

#[test]
fn concurrent_cpus_neither_lose_nor_duplicate_tasks() {
    const ROUNDS: usize = 20_000;
    const CPUS: usize = 4;
    let queue = Arc::new(RunQueue::<8>::new());
    for task in 0..8 {
        assert!(queue.push(task));
    }
    let runs = Arc::new([const { AtomicUsize::new(0) }; 8]);
    let workers: Vec<_> = (0..CPUS)
        .map(|_| {
            let (queue, runs) = (Arc::clone(&queue), Arc::clone(&runs));
            thread::spawn(move || {
                let mut done = 0;
                while done < ROUNDS {
                    // Each CPU runs a task for one slice and requeues it.
                    if let Some(task) = queue.pop() {
                        runs[usize::from(task)].fetch_add(1, Ordering::Relaxed);
                        assert!(queue.push(task));
                        done += 1;
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let total: usize = runs.iter().map(|count| count.load(Ordering::Relaxed)).sum();
    assert_eq!(total, ROUNDS * CPUS);
    assert_eq!(queue.len(), 8);
    let mut tasks: Vec<_> = (0..8).map(|_| queue.pop().unwrap()).collect();
    tasks.sort_unstable();
    assert_eq!(tasks, (0..8).collect::<Vec<_>>());
}

#[test]
fn producers_take_distinct_idle_cpus() {
    let idle = IdleSet::new();
    assert_eq!(idle.take_any(), None);
    idle.announce(200);
    idle.announce(5);
    idle.announce(1);
    idle.announce(63);
    assert_eq!(idle.take_any(), Some(1));
    assert!(!idle.withdraw(1), "a taken CPU still looked announced");
    assert!(idle.withdraw(5));
    assert_eq!(idle.cpus(), CpuMask::only(63) | CpuMask::only(200));
    assert_eq!(idle.take_any(), Some(63));
    assert_eq!(idle.take_any(), Some(200));
    assert_eq!(idle.take_any(), None);
}

#[test]
fn cpu_masks_hold_every_slot() {
    let mut mask = CpuMask::EMPTY;
    assert!(mask.is_empty());
    for cpu in [255, 0, 64, 63, 128] {
        assert!(mask.insert(cpu));
    }
    assert!(!mask.insert(64));
    assert_eq!(mask.count(), 5);
    assert!(mask.iter().eq([0, 63, 64, 128, 255]));
    assert!(mask.contains(255) && !mask.contains(254) && !mask.contains(MAX_CPUS));
    assert!(mask.remove(64));
    assert!(!mask.remove(64));
    assert_eq!(mask | CpuMask::only(64), {
        let mut joined = mask;
        joined |= CpuMask::only(64);
        joined
    });
    let shared = AtomicCpuMask::new();
    for cpu in [200, 70, 3] {
        assert!(shared.insert(cpu, Ordering::SeqCst));
    }
    assert!(!shared.insert(70, Ordering::SeqCst));
    assert!(shared.remove(3, Ordering::SeqCst));
    assert!(!shared.remove(3, Ordering::SeqCst));
    assert_eq!(shared.take_lowest(Ordering::SeqCst), Some(70));
    assert_eq!(shared.load(Ordering::SeqCst), CpuMask::only(200));
    assert_eq!(shared.take_lowest(Ordering::SeqCst), Some(200));
    assert_eq!(shared.take_lowest(Ordering::SeqCst), None);
}

#[test]
#[should_panic(expected = "CPU slot out of range")]
fn a_cpu_mask_rejects_slots_past_the_ceiling() {
    let mut mask = CpuMask::EMPTY;
    mask.insert(MAX_CPUS);
}

/// Every CPU of a full machine announces itself and producers take each one
/// exactly once.
#[test]
fn concurrent_producers_take_each_of_256_idle_cpus_once() {
    let idle = IdleSet::new();
    for cpu in 0..MAX_CPUS {
        idle.announce(cpu);
    }
    let taken: Vec<usize> = thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    while let Some(cpu) = idle.take_any() {
                        mine.push(cpu);
                    }
                    mine
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    let mut sorted = taken;
    sorted.sort_unstable();
    assert_eq!(sorted, (0..MAX_CPUS).collect::<Vec<_>>());
    assert!(idle.cpus().is_empty());
}

/// One consumer halts only through the announce-check protocol. A lost wakeup
/// would leave it halted with a task queued until the deadline.
#[test]
fn an_idle_cpu_cannot_miss_a_pushed_task() {
    const TASKS: usize = 50_000;
    const CPU: usize = 3;
    let queue = Arc::new(RunQueue::<4>::new());
    let idle = Arc::new(IdleSet::new());
    let wake = Arc::new(AtomicBool::new(false));
    let consumer = {
        let (queue, idle, wake) = (Arc::clone(&queue), Arc::clone(&idle), Arc::clone(&wake));
        thread::spawn(move || {
            let mut taken = 0;
            while taken < TASKS {
                if queue.pop().is_some() {
                    taken += 1;
                    continue;
                }
                idle.announce(CPU);
                if !queue.is_empty() {
                    idle.withdraw(CPU);
                    continue;
                }
                let deadline = Instant::now() + Duration::from_secs(10);
                while !wake.swap(false, Ordering::Acquire) {
                    assert!(Instant::now() < deadline, "lost wakeup after {taken} tasks");
                    std::hint::spin_loop();
                }
                idle.withdraw(CPU);
            }
        })
    };
    let mut pushed = 0;
    while pushed < TASKS {
        // Stop producing if the consumer failed, so its panic is reported.
        if consumer.is_finished() {
            break;
        }
        if queue.push(pushed as u8) {
            pushed += 1;
            if let Some(cpu) = idle.take_any() {
                assert_eq!(cpu, CPU);
                wake.store(true, Ordering::Release);
            }
        } else {
            std::hint::spin_loop();
        }
    }
    consumer.join().unwrap();
    assert!(queue.is_empty());
}

#[test]
fn ap_calls_serve_only_capability_free_operations() {
    assert_eq!(ap_call(user::EXIT_VECTOR, 0), Some(ApCall::Exit));
    assert_eq!(
        ap_call(user::TASK_CONTROL_VECTOR, user::TASK_YIELD),
        Some(ApCall::Yield)
    );
    for operation in [
        user::TASK_SPAWN,
        user::TASK_HEAP_GROW,
        user::TASK_SECURE_RANDOM,
        u64::MAX,
    ] {
        assert_eq!(
            ap_call(user::TASK_CONTROL_VECTOR, operation),
            Some(ApCall::Deny(user::TASK_DENIED))
        );
    }
    assert_eq!(
        ap_call(user::CONSOLE_WRITE_VECTOR, 0),
        Some(ApCall::Forward)
    );
    for vector in [user::IPC_VECTOR, user::RUN_SERVICE_VECTOR] {
        assert_eq!(ap_call(vector, 0), Some(ApCall::Deny(ipc::DENIED)));
    }
    assert_eq!(ap_call(0x85, 0), None);
    assert_eq!(ap_call(14, 0), None);
}

#[test]
fn console_bytes_are_newline_or_printable_ascii() {
    assert_eq!(user::console_byte(u64::from(b'\n')), Some(b'\n'));
    assert_eq!(user::console_byte(0x20), Some(b' '));
    assert_eq!(user::console_byte(0x7e), Some(b'~'));
    for value in [0, 7, 8, 0x0d, 0x1f, 0x7f, 0x80, 0x120, u64::MAX] {
        assert_eq!(user::console_byte(value), None, "{value:#x}");
    }
}

#[test]
fn console_lines_complete_on_newline_or_capacity() {
    let mut line = ConsoleLine::<4>::new();
    assert!(line.is_empty());
    assert_eq!(line.push(b'o'), None);
    assert_eq!(line.push(b'k'), None);
    assert_eq!(line.push(b'\n'), Some("ok"));
    assert!(line.is_empty());
    assert_eq!(line.push(b'\n'), Some(""));
    for byte in *b"abc" {
        assert_eq!(line.push(byte), None);
    }
    assert_eq!(line.push(b'd'), Some("abcd"));
    assert_eq!(line.push(b'e'), None);
    assert_eq!(line.push(b'\n'), Some("e"));
}

#[test]
fn system_call_text_word_unpacks_from_the_low_byte() {
    let mut word = USER_CALLS_TEXT_WORD;
    let mut text = Vec::new();
    while word != 0 {
        text.push(word as u8);
        word >>= 8;
    }
    assert_eq!(text, USER_CALLS_TEXT);
    assert_eq!(USER_CALLS_TEXT_WORD, 0x206f_6c6c_6568);
}

#[test]
fn cpu_queues_are_per_cpu_fifos_with_constant_time_removal() {
    let queues = CpuQueues::<1024>::new();
    assert!(!queues.has_work());
    assert_eq!(queues.push(0, 7), 1);
    assert_eq!(queues.push(0, 1023), 2);
    assert_eq!(queues.push(0, 3), 3);
    assert_eq!(queues.push(255, 9), 1);
    assert!(queues.has_work());
    assert_eq!((queues.len(0), queues.len(255)), (3, 1));
    assert_eq!(queues.queue_of(1023), Some(0));
    // Removing from the middle keeps the order of the others.
    assert_eq!(queues.remove(1023), Some(0));
    assert_eq!(queues.remove(1023), None);
    assert_eq!(queues.queue_of(1023), None);
    assert_eq!(queues.pop(0), Some(7));
    assert_eq!(queues.push(0, 1023), 2);
    assert_eq!(queues.pop(0), Some(3));
    // Removing the head and the tail.
    assert_eq!(queues.push(0, 4), 2);
    assert_eq!(queues.remove(1023), Some(0));
    assert_eq!(queues.remove(4), Some(0));
    assert_eq!(queues.pop(0), None);
    assert_eq!(queues.len(0), 0);
    assert_eq!(queues.pop(255), Some(9));
    assert!(!queues.has_work());
}

#[test]
#[should_panic(expected = "slot already queued")]
fn a_slot_is_queued_at_most_once() {
    let queues = CpuQueues::<16>::new();
    queues.push(1, 5);
    queues.push(2, 5);
}

#[test]
fn an_empty_cpu_steals_from_another_queue_first_in_first_out() {
    let queues = CpuQueues::<16>::new();
    assert_eq!(queues.take(3), None);
    queues.push(200, 1);
    queues.push(200, 2);
    queues.push(70, 3);
    // Its own queue first, then the lowest other CPU with work.
    queues.push(3, 4);
    assert_eq!(queues.take(3), Some((4, 3)));
    assert_eq!(queues.take(3), Some((3, 70)));
    assert_eq!(queues.take(3), Some((1, 200)));
    assert_eq!(queues.steal(200), None);
    assert_eq!(queues.take(200), Some((2, 200)));
    assert!(!queues.has_work());
}

/// The ordinary band takes the best slot near its head (ADR 0124).
#[test]
fn the_best_slot_in_a_window_leaves_the_queue_first() {
    let queues = CpuQueues::<16>::new();
    for slot in [5, 3, 7, 3 + 8, 1] {
        queues.push(0, slot);
    }
    // Lower residues modulo 8 come first; slot 1 lies outside a window of
    // four.
    let before = |a: usize, b: usize| a % 8 < b % 8;
    // Slots 3 and 11 tie, and the earlier one wins.
    assert_eq!(queues.best(0, 4, before), Some(3));
    assert_eq!(queues.len(0), 5);
    assert_eq!(queues.pop_best(0, 4, before, |_| false), Some(3));
    // Slot 1 is now inside the window.
    assert_eq!(queues.pop_best(0, 4, before, |_| false), Some(1));
    // A kept best stays queued, in place.
    assert_eq!(queues.pop_best(0, 4, before, |slot| slot == 11), None);
    assert_eq!(queues.len(0), 3);
    assert_eq!(queues.pop_best(0, 4, before, |_| false), Some(11));
    // Ties keep FIFO order.
    assert_eq!(queues.pop_best(0, 4, |_, _| false, |_| false), Some(5));
    assert_eq!(queues.pop_best(0, 1, before, |_| false), Some(7));
    assert_eq!(queues.pop_best(0, 4, before, |_| false), None);
    assert_eq!(queues.best(0, 4, before), None);
    assert!(!queues.has_work());
}

/// A thief steals only from the queues it may: the BSP's bound slots stay.
#[test]
fn stealing_among_chosen_queues_leaves_the_others() {
    let queues = CpuQueues::<16>::new();
    queues.push(0, 1);
    queues.push(5, 2);
    queues.push(9, 3);
    let mut victims = CpuMask::EMPTY;
    victims.insert(5);
    victims.insert(9);
    victims.insert(2);
    assert_eq!(queues.queued_cpus().iter().collect::<Vec<_>>(), [0, 5, 9]);
    assert_eq!(queues.steal_among(2, &victims), Some((2, 5)));
    assert_eq!(queues.steal_among(9, &victims), None);
    assert_eq!(queues.steal_among(2, &victims), Some((3, 9)));
    assert_eq!(queues.steal_among(2, &victims), None);
    assert_eq!(queues.queue_of(1), Some(0));
}

/// Eight CPUs run 512 tasks that each need several slices. A CPU takes from
/// its own queue or steals, and requeues an unfinished task on its own
/// queue. No task is lost, duplicated or run after it finished.
#[test]
fn concurrent_cpus_take_requeue_and_steal_without_losing_tasks() {
    run_slices(false);
}

#[test]
fn concurrent_cpus_migrate_between_ready_chains_without_duplicate_execution() {
    run_slices(true);
}

fn run_slices(mixed: bool) {
    const TASKS: usize = 512;
    const SLICES: usize = 20;
    const CPUS: usize = 8;
    let queues = CpuQueues::<TASKS>::new();
    let slices: Vec<AtomicUsize> = (0..TASKS).map(|_| AtomicUsize::new(0)).collect();
    let running: Vec<AtomicBool> = (0..TASKS).map(|_| AtomicBool::new(false)).collect();
    for task in 0..TASKS {
        queues.push(0, task);
    }
    let finished = AtomicUsize::new(0);
    let steals = AtomicUsize::new(0);
    let initial_steals = Barrier::new(CPUS);
    thread::scope(|scope| {
        for cpu in 0..CPUS {
            let (queues, slices, running, finished, steals, initial_steals) = (
                &queues,
                &slices,
                &running,
                &finished,
                &steals,
                &initial_steals,
            );
            scope.spawn(move || {
                // Let every worker contend for initial work before CPU 0
                // can drain the intake queue on a fast or busy host.
                let first = if cpu == 0 { None } else { queues.steal(cpu) };
                initial_steals.wait();
                if cpu != 0 {
                    let (task, source) = first.expect("worker did not steal from the intake");
                    assert_eq!(source, 0);
                    queues.push(cpu, task);
                    steals.fetch_add(1, Ordering::Relaxed);
                }
                let deadline = Instant::now() + Duration::from_secs(30);
                while finished.load(Ordering::SeqCst) < TASKS {
                    assert!(Instant::now() < deadline, "tasks were lost");
                    let Some((task, from)) = queues.take(cpu) else {
                        thread::yield_now();
                        continue;
                    };
                    if from != cpu {
                        steals.fetch_add(1, Ordering::Relaxed);
                    }
                    assert!(
                        !running[task].swap(true, Ordering::SeqCst),
                        "task ran twice"
                    );
                    let done = slices[task].fetch_add(1, Ordering::SeqCst) + 1;
                    running[task].store(false, Ordering::SeqCst);
                    if done < SLICES {
                        if mixed && (task + done) % 2 == 0 {
                            queues.push_preempted(cpu, task);
                        } else {
                            queues.push(cpu, task);
                        }
                    } else {
                        assert_eq!(done, SLICES);
                        finished.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
        }
    });
    assert!(
        slices
            .iter()
            .all(|count| count.load(Ordering::SeqCst) == SLICES)
    );
    assert!(steals.load(Ordering::Relaxed) >= CPUS - 1);
    assert!(!queues.has_work());
}

/// A CPU removes chosen slots while others pop and steal: each slot leaves
/// the queues exactly once.
#[test]
fn removal_races_with_stealing_without_duplicates() {
    const SLOTS: usize = 1000;
    let queues = CpuQueues::<SLOTS>::new();
    for slot in 0..SLOTS {
        queues.push(slot % 4, slot);
    }
    let taken: Vec<AtomicUsize> = (0..SLOTS).map(|_| AtomicUsize::new(0)).collect();
    thread::scope(|scope| {
        for cpu in 0..4 {
            let (queues, taken) = (&queues, &taken);
            scope.spawn(move || {
                while let Some((slot, _)) = queues.take(cpu) {
                    taken[slot].fetch_add(1, Ordering::SeqCst);
                }
            });
        }
        let (queues, taken) = (&queues, &taken);
        scope.spawn(move || {
            for slot in (0..SLOTS).rev().step_by(3) {
                if queues.remove(slot).is_some() {
                    taken[slot].fetch_add(1, Ordering::SeqCst);
                }
            }
        });
    });
    assert!(taken.iter().all(|count| count.load(Ordering::SeqCst) == 1));
    assert!(!queues.has_work());
}

mod channel {
    use super::*;
    use nova_abi::ipc::{CLOSED, DENIED, OK, RECEIVE, RECEIVE_WAIT, Reply, SEND};

    const CLIENT: usize = 0;
    const ECHO: usize = 1;

    fn send(role: usize) -> u64 {
        Channel::HANDLES[role].0
    }

    fn receive(role: usize) -> u64 {
        Channel::HANDLES[role].1
    }

    fn done(reply: Reply, wake: bool) -> ChannelCall {
        ChannelCall::Done { reply, wake }
    }

    #[test]
    fn a_word_sent_first_is_received_without_waiting() {
        let mut channel = Channel::new();
        assert_eq!(
            channel.call(CLIENT, SEND, send(CLIENT), 41),
            done(Reply::status(OK), false)
        );
        assert_eq!(
            channel.call(ECHO, RECEIVE_WAIT, receive(ECHO), 0),
            done(
                Reply {
                    status: OK,
                    value: 41
                },
                false
            )
        );
        assert_eq!(
            channel.call(ECHO, SEND, receive(ECHO), 1),
            done(Reply::status(DENIED), false)
        );
        assert_eq!(
            channel.call(CLIENT, RECEIVE, send(CLIENT), 0),
            done(Reply::status(DENIED), false)
        );
    }

    #[test]
    fn a_reply_that_arrives_while_parking_is_queued_by_the_parker() {
        let mut channel = Channel::new();
        assert_eq!(
            channel.call(ECHO, RECEIVE_WAIT, receive(ECHO), 0),
            ChannelCall::Park
        );
        // The client sends before the echo task's CPU released it.
        assert_eq!(
            channel.call(CLIENT, SEND, send(CLIENT), 7),
            done(Reply::status(OK), false)
        );
        assert!(channel.parked(ECHO));
        assert_eq!(
            channel.resume(ECHO),
            Some(Reply {
                status: OK,
                value: 7
            })
        );
        assert_eq!(channel.resume(ECHO), None);
    }

    #[test]
    fn a_parked_receiver_is_queued_by_its_sender() {
        let mut channel = Channel::new();
        assert_eq!(
            channel.call(CLIENT, RECEIVE_WAIT, receive(CLIENT), 0),
            ChannelCall::Park
        );
        assert!(!channel.parked(CLIENT));
        assert_eq!(
            channel.call(ECHO, SEND, send(ECHO), 8),
            done(Reply::status(OK), true)
        );
        assert_eq!(
            channel.resume(CLIENT),
            Some(Reply {
                status: OK,
                value: 8
            })
        );
    }

    #[test]
    fn an_exit_revokes_both_sides_and_wakes_the_peer_with_closed() {
        let mut channel = Channel::new();
        assert_eq!(
            channel.call(ECHO, RECEIVE_WAIT, receive(ECHO), 0),
            ChannelCall::Park
        );
        assert!(!channel.parked(ECHO));
        assert!(channel.close(CLIENT));
        assert_eq!(channel.resume(ECHO), Some(Reply::status(CLOSED)));
        assert_eq!(
            channel.call(ECHO, SEND, send(ECHO), 1),
            done(Reply::status(CLOSED), false)
        );
        assert_eq!(
            channel.call(ECHO, RECEIVE_WAIT, receive(ECHO), 0),
            done(Reply::status(CLOSED), false)
        );
        // A close while the peer is still parking leaves the reply for it.
        let mut channel = Channel::new();
        assert_eq!(
            channel.call(CLIENT, RECEIVE_WAIT, receive(CLIENT), 0),
            ChannelCall::Park
        );
        assert!(!channel.close(ECHO));
        assert!(channel.parked(CLIENT));
        assert_eq!(channel.resume(CLIENT), Some(Reply::status(CLOSED)));
    }

    /// Four CPUs run 64 client and echo pairs. Each slice is one call. A CPU
    /// takes a task from its queue or steals, serves the call under the
    /// channel lock, parks or requeues the task, and queues any task it
    /// woke on its own queue. Every client gets each reply exactly once and
    /// every echo task ends with CLOSED: from a resume if it parked before
    /// its client closed, or at once from its next receive otherwise.
    #[test]
    fn concurrent_cpus_exchange_messages_without_lost_wakeups() {
        const PAIRS: usize = 64;
        const ROUNDS: u64 = 200;
        const CPUS: usize = 4;
        #[derive(Clone, Copy, Default)]
        struct Task {
            // Client: the next value to send, and whether it awaits a reply.
            // Echo: the value to send back, if any.
            value: u64,
            awaiting: bool,
            pending: Option<u64>,
            done: bool,
        }
        let channels: Vec<SpinLock<Channel>> =
            (0..PAIRS).map(|_| SpinLock::new(Channel::new())).collect();
        let tasks: Vec<SpinLock<Task>> = (0..2 * PAIRS)
            .map(|id| {
                SpinLock::new(Task {
                    value: if id % 2 == 0 { 1 } else { 0 },
                    ..Task::default()
                })
            })
            .collect();
        let queues = CpuQueues::<{ 2 * PAIRS }>::new();
        for id in 0..2 * PAIRS {
            queues.push(id % CPUS, id);
        }
        let finished = AtomicUsize::new(0);
        thread::scope(|scope| {
            for cpu in 0..CPUS {
                let (channels, tasks, queues, finished) = (&channels, &tasks, &queues, &finished);
                scope.spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(30);
                    while finished.load(Ordering::SeqCst) < 2 * PAIRS {
                        assert!(Instant::now() < deadline, "a wakeup was lost");
                        let Some((id, _)) = queues.take(cpu) else {
                            thread::yield_now();
                            continue;
                        };
                        let (pair, role) = (id / 2, id % 2);
                        // The task lock stands for execution ownership.
                        let outcome = tasks[id].with(|task| {
                            assert!(!task.done);
                            channels[pair].with(|channel| {
                                if let Some(reply) = channel.resume(role) {
                                    task.pending = Some(reply.value);
                                    if reply.status == CLOSED {
                                        assert_eq!(role, ECHO);
                                        task.done = true;
                                        return (None, channel.close(role));
                                    }
                                }
                                let call = if role == CLIENT {
                                    if let Some(value) = task.pending.take() {
                                        assert_eq!(value, task.value + 1, "wrong reply");
                                        task.awaiting = false;
                                        task.value += 1;
                                    }
                                    if task.value > ROUNDS {
                                        task.done = true;
                                        return (None, channel.close(role));
                                    }
                                    if task.awaiting {
                                        channel.call(role, RECEIVE_WAIT, receive(role), 0)
                                    } else {
                                        task.awaiting = true;
                                        channel.call(role, SEND, send(role), task.value)
                                    }
                                } else if let Some(value) = task.pending.take() {
                                    channel.call(role, SEND, send(role), value + 1)
                                } else {
                                    channel.call(role, RECEIVE_WAIT, receive(role), 0)
                                };
                                (Some(call), false)
                            })
                        });
                        let (call, woke_on_close) = outcome;
                        let peer = id ^ 1;
                        match call {
                            None => {
                                finished.fetch_add(1, Ordering::SeqCst);
                                if woke_on_close {
                                    queues.push(cpu, peer);
                                }
                            }
                            // The client closed before this echo task asked
                            // again: its receive ends at once with CLOSED,
                            // without parking first.
                            Some(ChannelCall::Done { reply, wake }) if reply.status == CLOSED => {
                                assert_eq!(role, ECHO);
                                assert!(!wake);
                                tasks[id].with(|task| task.done = true);
                                assert!(!channels[pair].with(|channel| channel.close(role)));
                                finished.fetch_add(1, Ordering::SeqCst);
                            }
                            Some(ChannelCall::Done { reply, wake }) => {
                                assert_eq!(reply.status, OK);
                                if role == CLIENT && reply.value != 0 {
                                    // A receive answered at once.
                                    tasks[id].with(|task| task.pending = Some(reply.value));
                                } else if role == ECHO && reply.value != 0 {
                                    tasks[id].with(|task| task.pending = Some(reply.value));
                                }
                                queues.push(cpu, id);
                                if wake {
                                    queues.push(cpu, peer);
                                }
                            }
                            Some(ChannelCall::Park) => {
                                if channels[pair].with(|channel| channel.parked(role)) {
                                    queues.push(cpu, id);
                                }
                            }
                        }
                    }
                });
            }
        });
        for (id, task) in tasks.iter().enumerate() {
            task.with(|task| {
                assert!(task.done);
                if id % 2 == CLIENT {
                    assert_eq!(task.value, ROUNDS + 1);
                }
            });
        }
        assert!(!queues.has_work());
    }
}

mod kernel_lock {
    use nova_abi::smp::{KernelLock, LockCounts, MAX_CPUS};
    use std::{
        sync::{Arc, Barrier},
        thread,
    };

    /// Two fields that only stay equal if no two holders overlap.
    #[derive(Default)]
    struct Pair {
        first: u64,
        second: u64,
    }

    #[test]
    fn deferred_call_ticket_survives_recall_and_precedes_new_dispatch() {
        let lock = KernelLock::new(0_u64);
        let mut owner = lock.lock(0);
        let (deferred, waited) = lock.reserve(1);
        assert!(waited && !deferred.ready());
        let (later, _) = lock.reserve(2);
        assert!(!later.ready());
        *owner = 41;
        drop(owner);
        assert!(deferred.ready() && !later.ready());
        assert!(lock.try_lock(3).is_none());
        *deferred.enter() += 1;
        assert!(later.ready());
        assert_eq!(*later.enter(), 42);
        assert_eq!(
            lock.counts(),
            LockCounts {
                acquisitions: 3,
                waits: 2
            }
        );
    }

    #[test]
    fn acquisition_reports_match_contended_tickets() {
        let lock = KernelLock::new(());
        thread::scope(|scope| {
            let (first, waited) = lock.lock_with_wait(0);
            assert!(!waited);
            let next = scope.spawn(|| lock.lock_with_wait(1).1);
            // Keep the first guard until the second ticket has observed it.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while lock.counts().waits == 0 {
                assert!(std::time::Instant::now() < deadline, "ticket did not queue");
                thread::yield_now();
            }
            drop(first);
            assert!(next.join().unwrap());
        });
        assert_eq!(
            lock.counts(),
            LockCounts {
                acquisitions: 2,
                waits: 1
            }
        );
    }

    #[test]
    fn four_cpus_never_hold_the_lock_at_once() {
        const CPUS: usize = 4;
        const ROUNDS: u64 = 20_000;
        let lock = Arc::new(KernelLock::new(Pair::default()));
        let start = Arc::new(Barrier::new(CPUS));
        let workers: Vec<_> = (0..CPUS)
            .map(|cpu| {
                let (lock, start) = (Arc::clone(&lock), Arc::clone(&start));
                thread::spawn(move || {
                    start.wait();
                    for _ in 0..ROUNDS {
                        lock.with(cpu, |pair| {
                            assert_eq!(pair.first, pair.second);
                            assert_eq!(lock.holder(), Some(cpu));
                            pair.first += 1;
                            std::hint::spin_loop();
                            pair.second += 1;
                        });
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let total = CPUS as u64 * ROUNDS;
        lock.with(0, |pair| {
            assert_eq!((pair.first, pair.second), (total, total))
        });
        let counts = lock.counts();
        assert_eq!(counts.acquisitions, total + 1);
        assert!(counts.waits <= counts.acquisitions);
        assert_eq!(lock.holder(), None);
    }

    #[test]
    fn the_lock_reports_its_holder_and_counts() {
        let lock = KernelLock::new(7_u32);
        assert_eq!(lock.holder(), None);
        let value = lock.with(MAX_CPUS - 1, |value| {
            assert_eq!(lock.holder(), Some(MAX_CPUS - 1));
            *value += 1;
            *value
        });
        assert_eq!(value, 8);
        assert_eq!(lock.holder(), None);
        assert_eq!(
            lock.counts(),
            LockCounts {
                acquisitions: 1,
                waits: 0
            }
        );
        lock.reset_counts();
        assert_eq!(lock.counts(), LockCounts::default());
        // Another CPU takes the lock after the first released it.
        lock.with(3, |value| assert_eq!(*value, 8));
    }

    #[test]
    fn a_try_lock_succeeds_only_on_a_free_lock() {
        let lock = KernelLock::new(1_u32);
        {
            let mut guard = lock.try_lock(1).expect("the lock is free");
            assert_eq!(lock.holder(), Some(1));
            *guard += 1;
            assert!(lock.try_lock(2).is_none(), "a held lock was taken twice");
        }
        assert_eq!(lock.holder(), None);
        assert_eq!(*lock.try_lock(2).expect("the lock was released"), 2);
        // A failed attempt takes no ticket: an ordinary acquisition after it
        // does not wait forever.
        lock.with(3, |value| assert_eq!(*value, 2));
        assert_eq!(
            lock.counts(),
            LockCounts {
                acquisitions: 3,
                waits: 0
            }
        );
    }

    #[test]
    fn dispatch_respects_queued_work_and_counts_contention_once() {
        let lock = Arc::new(KernelLock::new(0_u32));
        let guard = lock.dispatch_lock(0);
        let mut waiters = Vec::new();
        for cpu in 1..16 {
            let first = Arc::clone(&lock);
            waiters.push(thread::spawn(move || *first.lock(cpu) += 1));
        }
        while lock.counts().waits < 15 {
            thread::yield_now();
        }
        let second = Arc::clone(&lock);
        let dispatcher = thread::spawn(move || {
            let mut held = second.dispatch_lock(16);
            assert_eq!(*held, 15);
            *held += 1;
        });
        // Hold through the bounded poll so the dispatcher must queue.
        while lock.counts().waits < 16 {
            thread::yield_now();
        }
        drop(guard);
        for waiter in waiters {
            waiter.join().unwrap();
        }
        dispatcher.join().unwrap();
        assert_eq!(
            lock.counts(),
            LockCounts {
                acquisitions: 17,
                waits: 16
            }
        );
        assert_eq!(*lock.dispatch_lock(0), 16);
    }

    #[test]
    fn a_try_lock_never_overtakes_a_waiting_cpu() {
        let lock = Arc::new(KernelLock::new(Pair::default()));
        let guard = lock.lock(0);
        let waiter = {
            let lock = Arc::clone(&lock);
            thread::spawn(move || lock.with(1, |pair| pair.first += 1))
        };
        // Wait until the waiter holds its ticket.
        while lock.counts().waits == 0 {
            std::hint::spin_loop();
        }
        drop(guard);
        // The waiter is served next, whatever this CPU tries.
        while lock.try_lock(2).is_none() {
            std::hint::spin_loop();
        }
        waiter.join().unwrap();
        lock.with(0, |pair| assert_eq!(pair.first, 1));
    }

    #[test]
    fn polling_cpus_and_queued_cpus_never_overlap() {
        const CPUS: usize = 4;
        const ROUNDS: u64 = 20_000;
        let lock = Arc::new(KernelLock::new(Pair::default()));
        let start = Arc::new(Barrier::new(CPUS));
        let workers: Vec<_> = (0..CPUS)
            .map(|cpu| {
                let (lock, start) = (Arc::clone(&lock), Arc::clone(&start));
                thread::spawn(move || {
                    start.wait();
                    for _ in 0..ROUNDS {
                        // Odd CPUs poll as APs do; even ones queue.
                        let mut guard = if cpu % 2 == 1 {
                            loop {
                                if let Some(guard) = lock.try_lock(cpu) {
                                    break guard;
                                }
                                std::hint::spin_loop();
                            }
                        } else {
                            lock.lock(cpu)
                        };
                        assert_eq!(guard.first, guard.second);
                        guard.first += 1;
                        std::hint::spin_loop();
                        guard.second += 1;
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let total = CPUS as u64 * ROUNDS;
        lock.with(0, |pair| {
            assert_eq!((pair.first, pair.second), (total, total))
        });
    }

    #[test]
    #[should_panic(expected = "kernel lock re-entered on its holder")]
    fn a_nested_acquisition_panics_instead_of_deadlocking() {
        let lock = KernelLock::new(());
        lock.with(2, |()| lock.with(2, |()| ()));
    }

    #[test]
    #[should_panic(expected = "CPU slot out of range")]
    fn a_slot_past_the_ceiling_is_refused() {
        KernelLock::new(()).with(MAX_CPUS, |()| ());
    }
}

#[test]
fn exclusive_sets_take_whole_cores() {
    // Eight CPUs, two threads per core: APIC IDs 0 to 7, slot order mixed.
    let apic_ids = [0, 1, 2, 3, 5, 4, 6, 7].map(Some);
    let mask = |cpus: &[usize]| {
        let mut mask = CpuMask::EMPTY;
        for &cpu in cpus {
            mask.insert(cpu);
        }
        mask
    };
    let mut eligible = mask(&[1, 2, 3, 4, 5, 6, 7]);
    // The BSP's core is shared, so its sibling never qualifies.
    assert_eq!(
        choose_cores(&apic_ids, &eligible, 1, 2),
        Some(mask(&[2, 3, 4, 5]))
    );
    assert_eq!(
        choose_cores(&apic_ids, &eligible, 1, 3),
        Some(mask(&[2, 3, 4, 5, 6, 7]))
    );
    assert_eq!(choose_cores(&apic_ids, &eligible, 1, 4), None);
    assert_eq!(choose_cores(&apic_ids, &eligible, 1, 0), None);
    // A core with one thread taken does not qualify.
    eligible.remove(4);
    assert_eq!(
        choose_cores(&apic_ids, &eligible, 1, 2),
        Some(mask(&[2, 3, 6, 7]))
    );
    // Without SMT every CPU is a core; absent slots are skipped.
    let single = [Some(0), None, Some(2), Some(3)];
    assert_eq!(
        choose_cores(&single, &mask(&[1, 2, 3]), 0, 2),
        Some(mask(&[2, 3]))
    );
    // Four threads per core.
    assert_eq!(
        choose_cores(&apic_ids, &mask(&[1, 2, 3, 4, 5, 6, 7]), 2, 1),
        Some(mask(&[4, 5, 6, 7]))
    );
}

#[test]
fn cpu_masks_intersect_and_subtract() {
    let mut a = CpuMask::EMPTY;
    let mut b = CpuMask::EMPTY;
    for cpu in [1, 64, 200] {
        a.insert(cpu);
    }
    for cpu in [64, 255] {
        b.insert(cpu);
    }
    assert_eq!(a.and(&b).iter().collect::<Vec<_>>(), [64]);
    assert_eq!(a.without(&b).iter().collect::<Vec<_>>(), [1, 200]);
}

#[test]
fn stale_idle_announcement_cannot_reserve_a_busy_cpu_twice() {
    let idle = IdleSet::new();
    idle.announce(1);
    assert_eq!(idle.take_eligible(|_| true), Some(1));
    idle.announce(1);
    idle.announce(2);
    assert_eq!(idle.take_eligible(|&cpu| cpu != 1), Some(2));
    assert_eq!(idle.take_any(), None);
    idle.announce(1);
    assert_eq!(idle.take_eligible(|_| true), Some(1));
}

#[test]
fn queues_use_runtime_storage_across_legacy_slot_boundary() {
    use nova_abi::smp::{Link, QueueSet};
    let links: Vec<_> = (0..2560).map(|_| Link::new()).collect();
    let queue = QueueSet::with_links(links);
    for slot in [4, 1279, 1280, 2559] {
        queue.push(1, slot);
    }
    assert_eq!(queue.remove(1280), Some(1));
    assert_eq!(queue.queue_of(1280), None);
    queue.push(0, 1280);
    assert_eq!(queue.pop(0), Some(1280));
    for slot in [4, 1279, 2559] {
        assert_eq!(queue.pop(1), Some(slot));
    }
    assert!(!queue.has_work());
}

#[test]
fn competing_yield_cannot_reclaim_itself_when_recall_wins() {
    let queues = CpuQueues::<8>::new();
    let claim_peer = || queues.pop_best(1, 16, |_, _| false, |best| best == 3);
    queues.push(1, 5);
    queues.push(1, 3);
    queues.push(2, 6);
    assert_eq!(queues.remove(5), Some(1));
    assert_eq!(claim_peer(), None);
    assert_eq!(queues.pop(2), Some(6));
    assert_eq!(queues.pop(1), Some(3));
    queues.push(1, 5);
    queues.push(1, 3);
    assert_eq!(claim_peer(), Some(5));
    assert_eq!(queues.remove(5), None);
    assert_eq!(queues.pop(1), Some(3));
    assert!(!queues.has_work());
}

#[test]
fn remote_placement_leaves_each_owner_its_ready_work() {
    use nova_abi::smp::ApPlacement;
    for timer in [false, true] {
        for recall_first in [false, true] {
            let shared = CpuQueues::<8>::new();
            let local = CpuQueues::<8>::new();
            shared.push(2, 6);
            local.push(1, 5);
            local.push(1, 3);
            let pressure = |cpu| ApPlacement::classify(cpu, shared.queued_cpus(), |mask| mask);
            // Even after the relay allowance is spent, a remote arrival
            // needs its owner to refill, not every CPU to start stealing.
            assert!(pressure(1).local_turn(timer, false, || false));
            assert!(!pressure(2).local_turn(timer, false, || false));
            if recall_first {
                assert_eq!(local.remove(5), Some(1));
            }
            let claim = local.pop_best(1, 16, |_, _| false, |best| best == 3);
            assert_eq!(claim, (!recall_first).then_some(5));
            assert_eq!(local.remove(5), None);
            assert_eq!(shared.pop(2), Some(6));
            // An arrival for this owner must win the next refill. The
            // outgoing context remains available even after a lost race.
            shared.push(1, 7);
            assert!(!pressure(1).local_turn(timer, false, || false));
            assert_eq!(shared.pop(1), Some(7));
            assert_eq!(local.pop(1), Some(3));
            assert!(!local.has_work() && !shared.has_work());
        }
    }
}

#[test]
fn admission_past_the_rank_window_retains_one_owner_and_reaches_the_tail() {
    use nova_abi::smp::{Admission, ORDINARY_WINDOW, admission};
    const N: usize = 1280;
    let q = CpuQueues::<N>::new();
    let empty = CpuMask::EMPTY;
    let owner = 1;
    q.push(owner, 0);
    for slot in 1..N {
        let route = admission(owner, q.len(owner), empty, empty, false);
        assert_eq!(
            route,
            if slot < ORDINARY_WINDOW {
                Admission::Window
            } else {
                Admission::Backlog
            }
        );
        q.push(owner, slot);
    }
    for mask in 1..8 {
        let set = |bit| {
            if mask & bit != 0 {
                CpuMask::only(owner)
            } else {
                empty
            }
        };
        assert_eq!(
            admission(owner, N, set(1), set(2), mask & 4 != 0),
            Admission::Shared
        );
    }
    // Recall interior and tail records, then reuse them on another CPU.
    for slot in [ORDINARY_WINDOW, N / 2, N - 1] {
        assert_eq!(q.remove(slot), Some(owner));
        q.push(2, slot);
    }
    let mut service = [0u32; N];
    for _ in 0..2 * (N - 3) {
        let slot = q
            .pop_best(
                owner,
                ORDINARY_WINDOW,
                |i, j| service[i] < service[j],
                |_| false,
            )
            .unwrap();
        service[slot] += 1;
        q.push(owner, slot);
    }
    for slot in [ORDINARY_WINDOW, N / 2, N - 1] {
        assert_eq!(q.pop(2), Some(slot));
    }
    for (slot, count) in service.into_iter().enumerate() {
        let recalled = [ORDINARY_WINDOW, N / 2, N - 1].contains(&slot);
        assert_eq!(count, if recalled { 0 } else { 2 });
    }
    assert_eq!(q.len(owner), N - 3);
}

/// A pick by key takes the slot a pairwise pick takes, and reads each
/// slot's key once, whatever other CPUs charge meanwhile.
#[test]
fn a_pick_by_key_reads_each_slot_once_and_agrees_with_pairwise_ranking() {
    use nova_abi::time::lighter;
    use std::cell::RefCell;
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    for _ in 0..2000 {
        let shares: [(u64, u64); 12] =
            core::array::from_fn(|_| (random(6) * (u64::MAX / 6), 1 + random(3) * 100));
        for a in shares {
            for b in shares {
                let exact = u128::from(a.0) * u128::from(b.1) < u128::from(b.0) * u128::from(a.1);
                assert_eq!(lighter(a, b), exact);
            }
        }
        let (keyed, pairwise) = (CpuQueues::<12>::new(), CpuQueues::<12>::new());
        for slot in 0..12 {
            for queues in [&keyed, &pairwise] {
                if slot % 3 == 0 {
                    queues.push_preempted(1, slot);
                } else {
                    queues.push(1, slot);
                }
            }
        }
        let window = 1 + random(6) as usize;
        for _ in 0..12 {
            let read = RefCell::new([0; 12]);
            let key = |slot: usize| {
                read.borrow_mut()[slot] += 1;
                shares[slot]
            };
            let before = |a: usize, b: usize| lighter(shares[a], shares[b]);
            let expected = pairwise.best(1, window, before);
            assert_eq!(
                keyed.best_by(1, window, key, |&a, &b| lighter(a, b)),
                expected.map(|slot| (slot, shares[slot]))
            );
            assert!(read.borrow().iter().all(|&count| count <= 1));
            let taken = keyed.pop_best_by(1, window, key, |&a, &b| lighter(a, b), |_| false);
            assert_eq!(taken, pairwise.pop_best(1, window, before, |_| false));
            assert_eq!(taken, expected);
        }
        assert!(!keyed.has_work());
    }
}

#[test]
fn preempted_payer_competes_across_the_cooperative_backlog() {
    use nova_abi::smp::ORDINARY_WINDOW;
    let q = CpuQueues::<1280>::new();
    for slot in 0..1278 {
        q.push(1, slot);
    }
    // Tail insertion in the old single FIFO hides even the lightest
    // payer from both the refill comparison and the actual dispatch.
    let before = |a, b| a > b;
    q.push(1, 1279);
    assert_eq!(
        q.best(1, ORDINARY_WINDOW, before),
        Some(ORDINARY_WINDOW - 1)
    );
    assert_eq!(q.remove(1279), Some(1));
    q.push_preempted(1, 1278);
    q.push_preempted(1, 1279);
    assert_eq!(q.best(1, ORDINARY_WINDOW, before), Some(1279));
    assert_eq!(q.pop_best(1, ORDINARY_WINDOW, before, |s| s == 1279), None);
    assert_eq!(q.len(1), 1280);
    assert_eq!(
        q.pop_best(1, ORDINARY_WINDOW, before, |_| false),
        Some(1279)
    );
    // Reversing the charge comparison immediately favors ordinary work.
    assert_eq!(
        q.pop_best(1, ORDINARY_WINDOW, |a, b| a < b, |_| false),
        Some(0)
    );
    assert_eq!(q.pop(1), Some(1278));
    for slot in 1..1278 {
        assert_eq!(q.pop(1), Some(slot));
    }
    assert!(!q.has_work());
}

#[test]
fn preempted_and_cooperative_links_survive_withdrawal_and_reuse() {
    for mask in 0..64 {
        let q = CpuQueues::<6>::new();
        for slot in 0..6 {
            if slot % 2 == 0 {
                q.push(1, slot);
            } else {
                q.push_preempted(1, slot);
            }
        }
        for slot in 0..6 {
            if mask & (1 << slot) != 0 {
                assert_eq!(q.remove(slot), Some(1));
                if slot % 2 == 0 {
                    q.push_preempted(2, slot);
                } else {
                    q.push(2, slot);
                }
            }
        }
        for cpu in [1, 2] {
            let mut remaining: Vec<_> = (0..6)
                .filter(|s| (mask & (1 << s) == 0) == (cpu == 1))
                .collect();
            let mut first = cpu - 1;
            while !remaining.is_empty() {
                let i = remaining.iter().position(|s| s % 2 == first).unwrap_or(0);
                let expected = remaining.remove(i);
                assert_eq!(q.pop(cpu), Some(expected));
                first = 1 - expected % 2;
            }
            assert_eq!(q.len(cpu), 0);
        }
        assert!(!q.has_work());
    }
}

/// A mailbox sender queues work on an AP without the runtime lock while the
/// AP goes idle and a runtime owner takes and returns its announcement.
/// Explore every interleaving of their atomic steps. Without the owner's
/// recheck an AP can sleep beside queued work, which stopped a guest.
#[test]
fn a_direct_answer_never_leaves_its_ap_asleep() {
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
    struct State {
        queued: bool,
        idle: bool,
        wake: bool,
        taken: bool,
        reserved: bool,
        halted: bool,
        steps: [u8; 3],
    }
    fn step(mut s: State, who: usize, recheck: bool) -> Option<State> {
        let at = s.steps[who];
        s.steps[who] += 1;
        match (who, at) {
            // Sender: reserve, queue, withdraw again, interrupt.
            (0, 0) => s.reserved = core::mem::take(&mut s.idle),
            (0, 1) => s.queued = true,
            (0, 2) => s.reserved |= core::mem::take(&mut s.idle),
            (0, 3) => s.wake |= s.reserved,
            // AP: announce, look at the queue, halt.
            (1, 0) => s.idle = true,
            (1, 1) => s.halted = !s.queued,
            // Owner: take the announcement, look at the queue. Give the AP
            // back and look again.
            (2, 0) => s.taken = core::mem::take(&mut s.idle),
            (2, 1) => {
                if s.taken && s.queued {
                    s.wake |= recheck;
                    s.taken = false;
                }
            }
            (2, 2) => s.idle |= s.taken,
            (2, 3) => {
                if recheck && s.taken && s.queued && core::mem::take(&mut s.idle) {
                    s.wake = true;
                }
            }
            _ => return None,
        }
        Some(s)
    }
    fn lost(recheck: bool) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut open = vec![State::default()];
        let mut lost = 0;
        while let Some(state) = open.pop() {
            if !seen.insert(state) {
                continue;
            }
            let next: Vec<_> = (0..3).filter_map(|i| step(state, i, recheck)).collect();
            if next.is_empty() {
                lost += usize::from(state.queued && state.halted && !state.wake);
            }
            open.extend(next);
        }
        lost
    }
    assert_eq!(lost(true), 0);
    assert_ne!(lost(false), 0);
}

#[test]
fn a_limited_boot_spreads_over_cores_before_it_uses_their_siblings() {
    use nova_abi::smp::choose_cpus;
    let pick = |ids: &[u32], bootstrap, shift, limit| {
        choose_cpus(ids, bootstrap, shift, limit)
            .iter()
            .collect::<Vec<_>>()
    };
    // Four cores of two threads, siblings adjacent, then listed last.
    let adjacent = [0, 1, 2, 3, 4, 5, 6, 7];
    assert_eq!(pick(&adjacent, 0, 1, 1), [0]);
    assert_eq!(pick(&adjacent, 0, 1, 2), [0, 2]);
    assert_eq!(pick(&adjacent, 0, 1, 4), [0, 2, 4, 6]);
    assert_eq!(pick(&adjacent, 0, 1, 5), [0, 1, 2, 4, 6]);
    assert_eq!(pick(&[0, 2, 4, 6, 1, 3, 5, 7], 0, 1, 4), [0, 1, 2, 3]);
    // The bootstrap CPU always stays, even as a second thread.
    assert_eq!(pick(&adjacent, 3, 1, 2), [0, 3]);
    assert_eq!(pick(&adjacent, 0, 1, 99).len(), 8);
    assert_eq!(pick(&adjacent, 0, 0, 3), [0, 1, 2]);
}
