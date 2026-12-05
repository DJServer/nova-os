use nova_abi::smp::{Mailbox, Residency, user_protection_read};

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
    for cpu in 0..64 {
        assert!(root.pin(cpu));
    }
    assert_eq!(root.cpus(), u64::MAX);
    assert!(!root.pin(0));
    assert!(!root.pin(64));
    assert!(!root.unpin(usize::MAX));
    assert!(!root.retire());
    for cpu in 0..64 {
        assert!(root.unpin(cpu));
    }
    assert!(!root.unpin(0));
    assert_eq!(root.cpus(), 0);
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
        for cpu in [0, 63] {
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
        assert_eq!(cpus, (1 << 63) | 1);
        assert!(edit_blocked);
        assert!(retire_blocked);
    });
    assert_eq!(root.cpus(), 0);
    assert!(root.retire());
}

#[test]
fn execution_ownership_survives_temporary_unpin_and_heap_edits() {
    let root = Residency::new();
    assert!(!root.claim_execution(64));
    assert!(root.claim_execution(0));
    assert!(!root.claim_execution(0));
    assert!(!root.release_execution(64));
    assert!(!root.release_execution(1));
    assert!(root.pin(0));
    assert!(root.unpin(0));
    assert_eq!(root.cpus(), 0);
    assert_eq!(root.execution_cpu(), Some(0));
    assert!(!root.retire());
    {
        let _edit = root.edit().unwrap();
        assert!(!root.pin(0));
        assert!(!root.claim_execution(63));
        assert!(!root.retire());
    }
    assert_eq!(root.execution_cpu(), Some(0));
    assert!(root.release_execution(0));
    assert!(root.claim_execution(63));
    assert_eq!(root.execution_cpu(), Some(63));
    assert!(!root.release_execution(0));
    assert!(root.release_execution(63));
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
        let ap = claim(63);
        start.wait();
        attempted.wait();
        let bsp_claimed = bsp.join().unwrap();
        let ap_claimed = ap.join().unwrap();
        assert_ne!(bsp_claimed, ap_claimed);
        let owner = if bsp_claimed { 0 } else { 63 };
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
