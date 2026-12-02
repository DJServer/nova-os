/// Register protocol for the bounded bootstrap mailbox.
pub const SEND: u64 = 1;
pub const RECEIVE: u64 = 2;
pub const RECEIVE_WAIT: u64 = 3;
pub const OK: u64 = 0;
pub const DENIED: u64 = 1;
pub const FULL: u64 = 2;
pub const EMPTY: u64 = 3;
pub const CLOSED: u64 = 4;
pub const INVALID_OPERATION: u64 = 5;
pub const WOULD_BLOCK: u64 = 6;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u64,
    pub value: u64,
}

impl Reply {
    pub const fn status(status: u64) -> Self {
        Self { status, value: 0 }
    }
}

#[derive(Clone, Copy)]
pub enum Right {
    Send,
    Receive,
}

#[derive(Clone, Copy)]
pub struct Capability {
    pub handle: u64,
    pub right: Right,
}

#[derive(Default)]
pub struct Mailbox {
    pending: Option<u64>,
    sender_closed: bool,
    receiver_closed: bool,
}

impl Mailbox {
    pub const fn new() -> Self {
        Self {
            pending: None,
            sender_closed: false,
            receiver_closed: false,
        }
    }

    /// The trusted caller supplies the capability assigned to the calling task.
    pub fn call(
        &mut self,
        capability: Capability,
        operation: u64,
        handle: u64,
        value: u64,
    ) -> Reply {
        if handle != capability.handle {
            return Reply::status(DENIED);
        }
        match (operation, capability.right) {
            (SEND, Right::Send) => self.send(value),
            (RECEIVE | RECEIVE_WAIT, Right::Receive) => self.receive(),
            (SEND | RECEIVE | RECEIVE_WAIT, _) => Reply::status(DENIED),
            _ => Reply::status(INVALID_OPERATION),
        }
    }

    pub fn close(&mut self, right: Right) {
        match right {
            Right::Send => self.sender_closed = true,
            Right::Receive => {
                self.receiver_closed = true;
                self.pending = None;
            }
        }
    }

    fn send(&mut self, value: u64) -> Reply {
        if self.sender_closed || self.receiver_closed {
            return Reply::status(CLOSED);
        }
        if self.pending.is_some() {
            return Reply::status(FULL);
        }
        self.pending = Some(value);
        Reply::status(OK)
    }

    fn receive(&mut self) -> Reply {
        if self.receiver_closed {
            return Reply::status(CLOSED);
        }
        match self.pending.take() {
            Some(value) => Reply { status: OK, value },
            None if self.sender_closed => Reply::status(CLOSED),
            None => Reply::status(EMPTY),
        }
    }
}
