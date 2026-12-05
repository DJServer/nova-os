use nova_abi::smp::Mailbox;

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
