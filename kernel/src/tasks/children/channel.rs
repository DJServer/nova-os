use nova_abi::{
    ipc::{
        CLOSED, Capability, DENIED, EMPTY, Mailbox, OK, RECEIVE_WAIT, Reply, Right, WOULD_BLOCK,
    },
    user::{
        CHILD_IPC_BASE, CHILD_IPC_STRIDE, CHILD_REPLY_RECEIVE, CHILD_REPLY_SEND,
        CHILD_REQUEST_RECEIVE, CHILD_REQUEST_SEND,
    },
};

pub(super) struct Grant {
    pub id: u64,
    pub base: u64,
    request: Mailbox,
    reply: Mailbox,
    reply_only: bool,
}

impl Grant {
    pub(super) fn new(id: u64) -> Option<Self> {
        let base = CHILD_IPC_BASE.checked_add(id.checked_mul(CHILD_IPC_STRIDE)?)?;
        base.checked_add(CHILD_IPC_STRIDE - 1)?;
        Some(Self {
            id,
            base,
            request: Mailbox::new(),
            reply: Mailbox::new(),
            reply_only: false,
        })
    }

    pub(super) fn contains(&self, handle: u64) -> bool {
        handle
            .checked_sub(self.base)
            .is_some_and(|offset| offset < CHILD_IPC_STRIDE)
    }

    pub(super) fn call(&mut self, parent: bool, operation: u64, handle: u64, value: u64) -> Reply {
        let (mailbox, right) = match (parent, self.reply_only, handle - self.base) {
            (true, false, CHILD_REQUEST_SEND) => (&mut self.request, Right::Send),
            (true, _, CHILD_REPLY_RECEIVE) => (&mut self.reply, Right::Receive),
            (false, false, CHILD_REQUEST_RECEIVE) => (&mut self.request, Right::Receive),
            (false, false, CHILD_REPLY_SEND) => (&mut self.reply, Right::Send),
            _ => return Reply::status(DENIED),
        };
        let reply = mailbox.call(Capability { handle, right }, operation, handle, value);
        if operation == RECEIVE_WAIT && reply.status == EMPTY {
            return Reply::status(WOULD_BLOCK);
        }
        reply
    }

    pub(super) fn finish(&mut self) {
        self.request.close(Right::Receive);
        self.reply.close(Right::Send);
        self.reply_only = true;
    }

    pub(super) fn drained(&self, parent: bool, handle: u64, reply: Reply) -> bool {
        self.reply_only
            && parent
            && handle == self.base + CHILD_REPLY_RECEIVE
            && matches!(reply.status, OK | CLOSED)
    }
}
