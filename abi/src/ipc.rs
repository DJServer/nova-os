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

/// One pair of links in each task record. Registration and unlink run
/// under the scheduler and mailbox guards in that order. Only a task's
/// recorded mailbox may unlink it, always before slot reuse.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitLinks {
    previous: Option<u16>,
    next: Option<u16>,
}

impl WaitLinks {
    pub const EMPTY: Self = Self {
        previous: None,
        next: None,
    };
}

pub trait WaitStore {
    fn links(&mut self, slot: usize) -> &mut WaitLinks;
}

#[derive(Default)]
pub struct WaitQueue {
    first: Option<u16>,
    last: Option<u16>,
    shared: bool,
}

impl WaitQueue {
    pub fn front(&self) -> Option<usize> {
        self.first.map(usize::from)
    }

    /// The caller has checked that this task is not already waiting.
    pub fn register(&mut self, tasks: &mut impl WaitStore, slot: usize, shared: bool) -> bool {
        if self.first.is_some() && !(shared && self.shared) {
            return false;
        }
        let id = u16::try_from(slot).expect("task index fits");
        assert_eq!(*tasks.links(slot), WaitLinks::default());
        if let Some(tail) = self.last {
            assert_ne!(tail, id);
            tasks.links(usize::from(tail)).next = Some(id);
            tasks.links(slot).previous = Some(tail);
        } else {
            self.first = Some(id);
        }
        self.last = Some(id);
        self.shared = shared;
        true
    }

    /// Register the first waiter without touching its task links. TABLE
    /// alone covers this. A later waiter joins behind it under both guards.
    pub fn register_sole(&mut self, slot: usize, shared: bool) -> bool {
        if self.first.is_some() {
            return false;
        }
        let id = u16::try_from(slot).expect("task index fits");
        self.first = Some(id);
        self.last = Some(id);
        self.shared = shared;
        true
    }

    /// The only waiter, if there is exactly one.
    pub fn sole(&self) -> Option<usize> {
        self.front().filter(|_| self.first == self.last)
    }

    /// A sole waiter has no task links. TABLE alone can commit its reply
    /// without borrowing a task page in this case.
    pub fn take_sole(&mut self, slot: usize) -> bool {
        if self.sole() != Some(slot) {
            return false;
        }
        *self = Self::default();
        true
    }

    /// The scheduler has established membership from the task's wait entry
    /// or from the queue head. Cancellation may target an interior node.
    pub fn unlink(&mut self, tasks: &mut impl WaitStore, slot: usize) {
        let id = Some(u16::try_from(slot).expect("task index fits"));
        let WaitLinks { previous, next } = core::mem::take(tasks.links(slot));
        if let Some(prev) = previous {
            let left = tasks.links(usize::from(prev));
            assert_eq!(left.next, id);
            left.next = next;
        } else {
            assert_eq!(self.first, id);
            self.first = next;
        }
        if let Some(next) = next {
            let right = tasks.links(usize::from(next));
            assert_eq!(right.previous, id);
            right.previous = previous;
        } else {
            assert_eq!(self.last, id);
            self.last = previous;
        }
    }
}

#[test]
fn mailbox_waiters_preserve_exclusivity_fifo_and_reuse() {
    struct Tasks([WaitLinks; 5]);
    impl WaitStore for Tasks {
        fn links(&mut self, slot: usize) -> &mut WaitLinks {
            &mut self.0[slot]
        }
    }
    let mut tasks = Tasks([WaitLinks::default(); 5]);
    for cancel in 0..4 {
        let mut q = WaitQueue::default();
        assert!(q.register(&mut tasks, 0, false));
        assert!(!q.register(&mut tasks, 1, true));
        assert!(q.take_sole(0));
        for i in 0..4 {
            assert!(q.register(&mut tasks, i, true));
        }
        assert!(!q.register(&mut tasks, 4, false));
        assert!(!q.take_sole(0));
        q.unlink(&mut tasks, cancel);
        let mut unrelated = WaitQueue::default();
        assert!(unrelated.register(&mut tasks, cancel, true));
        for i in (0..4).filter(|&i| i != cancel) {
            assert_eq!(q.front(), Some(i));
            q.unlink(&mut tasks, i);
        }
        assert_eq!(q.front(), None);
        assert!(unrelated.take_sole(cancel));
        assert_eq!(tasks.0, [WaitLinks::default(); 5]);
    }
}

#[test]
fn a_sole_waiter_joins_the_task_links_only_when_a_neighbour_arrives() {
    struct Tasks([WaitLinks; 4]);
    impl WaitStore for Tasks {
        fn links(&mut self, slot: usize) -> &mut WaitLinks {
            &mut self.0[slot]
        }
    }
    let mut tasks = Tasks([WaitLinks::EMPTY; 4]);
    let mut queue = WaitQueue::default();
    assert!(queue.register_sole(1, true));
    assert_eq!(queue.sole(), Some(1));
    assert!(!queue.register_sole(2, true) && !queue.register(&mut tasks, 2, false));
    // Delivery without task links, then reuse.
    assert!(queue.take_sole(1) && queue.front().is_none());
    assert!(queue.register_sole(1, true));
    assert!(queue.register(&mut tasks, 2, true));
    assert_eq!(queue.sole(), None);
    assert!(!queue.take_sole(1));
    // Cancel the waiter that registered without links.
    queue.unlink(&mut tasks, 1);
    assert_eq!(queue.sole(), Some(2));
    assert!(queue.take_sole(2) || tasks.0[2] == WaitLinks::EMPTY);
    assert_eq!(tasks.0, [WaitLinks::EMPTY; 4]);
    // Exclusive waits accept no neighbour.
    assert!(queue.register_sole(3, false) && !queue.register(&mut tasks, 1, true));
}
