//! Host prototype. The trusted broker attaches a bounded grant alongside
//! a message. The word in the mailbox remains entirely client-controlled.
use super::{Tree, create, remove, tree};
use nova_abi::{
    domains::{Capabilities, Capability, Id, ROOT, SYSTEM, rights},
    ipc,
};

struct Grant {
    payer: Id,
    left: u64,
    revoked: bool,
}

impl Grant {
    // Prototype issuance by the resource manager. Do not give the
    // worker CONFIGURE and do not expose this as an ABI right.
    fn issue(tree: &Tree, manager: &Capabilities, slot: u64, cycles: u64) -> Option<Self> {
        let payer = manager.check(tree, slot, rights::CONFIGURE).ok()?.domain;
        (cycles > 0 && !matches!(payer.index(), ROOT | SYSTEM)).then_some(Self {
            payer,
            left: cycles,
            revoked: false,
        })
    }
}

#[derive(Default)]
struct Endpoint {
    queue: ipc::Mailbox,
    pending: Option<Grant>,
}

impl Endpoint {
    fn send(&mut self, grant: Grant, payload: u64) -> Result<(), Grant> {
        let right = ipc::Capability {
            handle: 1,
            right: ipc::Right::Send,
        };
        if self.queue.call(right, ipc::SEND, 1, payload).status != ipc::OK {
            return Err(grant);
        }
        assert!(self.pending.replace(grant).is_none());
        Ok(())
    }
    fn cancel(&mut self) -> Option<u64> {
        let request = self.pending.as_mut()?;
        request.revoked = true;
        Some(std::mem::take(&mut request.left))
    }
    fn receive(&mut self, tree: &Tree) -> Option<(u64, Grant)> {
        let right = ipc::Capability {
            handle: 1,
            right: ipc::Right::Receive,
        };
        let reply = self.queue.call(right, ipc::RECEIVE, 1, 0);
        if reply.status != ipc::OK {
            return None;
        }
        let grant = self.pending.take().unwrap();
        (tree.is_live(grant.payer) && !grant.revoked).then_some((reply.value, grant))
    }
}

struct Worker {
    service: Id,
    payer: Id,
}

// Borrowing the same grant for a nested call prevents parallel spending.
// Drop models the broker's cleanup on every terminal path.
struct Call<'a> {
    worker: &'a mut Worker,
    previous: Id,
    budget: &'a mut Grant,
}

impl Worker {
    fn enter<'a>(&'a mut self, tree: &Tree, budget: &'a mut Grant) -> Option<Call<'a>> {
        if !tree.is_live(self.service)
            || !tree.is_live(budget.payer)
            || budget.revoked
            || budget.left == 0
        {
            return None;
        }
        let previous = std::mem::replace(&mut self.payer, budget.payer);
        Some(Call {
            worker: self,
            previous,
            budget,
        })
    }
}
impl Drop for Call<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.budget.revoked = true;
        }
        self.worker.payer = self.previous;
    }
}
impl Call<'_> {
    fn spend(&mut self, tree: &mut Tree, cycles: u64) -> bool {
        if self.budget.revoked
            || !tree.is_live(self.worker.payer)
            || !tree.is_live(self.worker.service)
        {
            return false;
        }
        let Some(left) = self.budget.left.checked_sub(cycles) else {
            return false;
        };
        tree.charge_time(self.worker.payer.index(), cycles);
        self.budget.left = left;
        true
    }
}
fn manager(id: Id) -> Capabilities {
    Capabilities::with(Capability {
        domain: id,
        rights: rights::CONFIGURE,
    })
}

#[test]
fn pooled_worker_spends_only_the_attached_grant() {
    let mut t = tree();
    let a = create(&mut t, ROOT);
    let b = create(&mut t, ROOT);
    let service = t.id(SYSTEM).unwrap();
    let mut w = Worker {
        service,
        payer: service,
    };
    let mut endpoint = Endpoint::default();
    for (payer, other) in [(a, b), (b, a), (a, b)] {
        let budget = Grant::issue(&t, &manager(payer), 0, 10).unwrap();
        assert!(endpoint.send(budget, other.index() as u64).is_ok());
        let refused = endpoint
            .send(Grant::issue(&t, &manager(other), 0, 99).unwrap(), 0)
            .err()
            .unwrap();
        assert_eq!(refused.left, 99);
        let (word, mut grant) = endpoint.receive(&t).unwrap();
        assert_eq!(word, other.index() as u64);
        assert!(endpoint.receive(&t).is_none());
        {
            let mut call = w.enter(&t, &mut grant).unwrap();
            assert_eq!(call.worker.service, service);
            assert_eq!(call.worker.payer, payer);
            assert!(call.spend(&mut t, 4));
            let mut storage = Worker {
                service,
                payer: service,
            };
            assert!(storage.enter(&t, call.budget).unwrap().spend(&mut t, 6));
            assert_eq!(storage.payer, service);
            assert!(!call.spend(&mut t, 1));
        }
        assert_eq!(w.payer, service);
        assert!(w.enter(&t, &mut grant).is_none());
    }
    assert_eq!(
        (
            t.own_time(a.index()),
            t.own_time(b.index()),
            t.own_time(SYSTEM),
            t.total_time(ROOT)
        ),
        (20, 10, 0, 30)
    );
}

#[test]
fn cancellation_revocation_crash_and_slot_reuse() {
    let mut t = tree();
    let a = create(&mut t, ROOT);
    let service = t.id(SYSTEM).unwrap();
    let mut worker = Worker {
        service,
        payer: service,
    };
    let member = Capabilities::with(Capability {
        domain: a,
        rights: rights::MEMBER,
    });
    assert!(Grant::issue(&t, &member, 0, 1).is_none());
    let mut grant = Grant::issue(&t, &manager(a), 0, 10).unwrap();
    {
        let mut call = worker.enter(&t, &mut grant).unwrap();
        assert!(call.spend(&mut t, 3));
        call.budget.revoked = true;
        assert!(!call.spend(&mut t, 2));
    }
    assert_eq!(worker.payer, service);
    assert!(worker.enter(&t, &mut grant).is_none());
    let mut fresh = Grant::issue(&t, &manager(a), 0, 8).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut call = worker.enter(&t, &mut fresh).unwrap();
            assert!(call.spend(&mut t, 2));
            panic!("worker stopped");
        }))
        .is_err()
    );
    assert_eq!(worker.payer, service);
    assert_eq!(fresh.left, 6);
    assert_eq!(t.own_time(a.index()), 5);
    let mut endpoint = Endpoint::default();
    assert!(worker.enter(&t, &mut fresh).is_none());
    assert!(
        endpoint
            .send(Grant::issue(&t, &manager(a), 0, 7).unwrap(), 0)
            .is_ok()
    );
    assert_eq!(endpoint.cancel(), Some(7));
    assert_eq!(endpoint.cancel(), Some(0));
    assert!(endpoint.receive(&t).is_none());
    assert!(
        endpoint
            .send(Grant::issue(&t, &manager(a), 0, 6).unwrap(), 0)
            .is_ok()
    );
    remove(&mut t, a);
    let next = create(&mut t, ROOT);
    assert_eq!(a.index(), next.index());
    assert!(endpoint.receive(&t).is_none());
    assert_eq!(t.own_time(next.index()), 0);
}
