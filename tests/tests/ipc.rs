use nova_abi::ipc::{
    CLOSED, Capability, DENIED, EMPTY, FULL, INVALID_OPERATION, Mailbox, OK, RECEIVE, RECEIVE_WAIT,
    Reply, Right, SEND,
};

const SENDER: Capability = Capability {
    handle: 16,
    right: Right::Send,
};
const RECEIVER: Capability = Capability {
    handle: 32,
    right: Right::Receive,
};

fn reply(status: u64, value: u64) -> Reply {
    Reply { status, value }
}

#[test]
fn denial_and_backpressure_preserve_the_pending_message() {
    let mut mailbox = Mailbox::new();
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(EMPTY, 0));
    assert_eq!(mailbox.call(SENDER, SEND, 32, 7), reply(DENIED, 0));
    assert_eq!(mailbox.call(SENDER, SEND, 16, 0), reply(OK, 0));
    assert_eq!(mailbox.call(SENDER, 99, 16, 7), reply(INVALID_OPERATION, 0));
    assert_eq!(mailbox.call(SENDER, RECEIVE, 16, 0), reply(DENIED, 0));
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 16, 0), reply(DENIED, 0));
    assert_eq!(mailbox.call(RECEIVER, SEND, 32, 7), reply(DENIED, 0));
    assert_eq!(mailbox.call(SENDER, SEND, 16, 7), reply(FULL, 0));
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(OK, 0));
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(EMPTY, 0));
}

#[test]
fn sender_closes_after_draining_and_receiver_closes_by_discarding() {
    let mut mailbox = Mailbox::new();
    assert_eq!(mailbox.call(SENDER, SEND, 16, u64::MAX), reply(OK, 0));
    mailbox.close(Right::Send);
    assert_eq!(mailbox.call(SENDER, SEND, 16, 7), reply(CLOSED, 0));
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(OK, u64::MAX));
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(CLOSED, 0));

    let mut mailbox = Mailbox::new();
    assert_eq!(mailbox.call(SENDER, SEND, 16, 9), reply(OK, 0));
    mailbox.close(Right::Receive);
    assert_eq!(mailbox.call(RECEIVER, RECEIVE, 32, 0), reply(CLOSED, 0));
    assert_eq!(mailbox.call(SENDER, SEND, 16, 7), reply(CLOSED, 0));
}

#[test]
fn wait_receive_checks_rights_and_drains_a_closed_sender_once() {
    let mut mailbox = Mailbox::new();
    assert_eq!(mailbox.call(RECEIVER, RECEIVE_WAIT, 32, 0), reply(EMPTY, 0));
    assert_eq!(mailbox.call(SENDER, SEND, 16, 21), reply(OK, 0));
    mailbox.close(Right::Send);
    assert_eq!(mailbox.call(SENDER, RECEIVE_WAIT, 16, 0), reply(DENIED, 0));
    assert_eq!(
        mailbox.call(RECEIVER, RECEIVE_WAIT, 16, 0),
        reply(DENIED, 0)
    );
    assert_eq!(mailbox.call(RECEIVER, RECEIVE_WAIT, 32, 0), reply(OK, 21));
    assert_eq!(
        mailbox.call(RECEIVER, RECEIVE_WAIT, 32, 0),
        reply(CLOSED, 0)
    );
}
