# ADR 0177 — Queue blocked mailbox receivers

[ADR 0180](0180-ipc-endpoints.md) replaces TABLE below with one endpoint
lock per mailbox and lets a sole worker wait without RUNTIME.

## Diagnosis

The task-scale guest grants twenty receivers per tenant access to one
request mailbox. Under [ADR 0114](0114-mailbox-waits.md) one receiver
can sleep. The other nineteen get TASK_BUSY on an empty mailbox, yield
and try again. With 64 tenants up to 1216 workers without messages are
runnable. Even the TABLE-only path can generate this workload. Improving
dispatch of those yields cannot make idle workers sleep.

There is a separate ownership problem. Shared placement owns task
records, but a local AP queue owns unlinked loan contexts and PAIR owns
detached BSP spaces. General access via RuntimeSlot::synchronized
restores the latter. Ready queues per CPU do not by themselves make
these transfers independent. Preserving PAIR indiscriminately around
mailbox operations previously stalled the sibling probe. That change
is absent here. D01 and D07 remain open.

## Comparisons

- [seL4 endpoint.c](https://github.com/seL4/seL4/blob/master/src/object/endpoint.c)
  queues blocked threads on the endpoint and takes one receiver from
  the head when a sender arrives. Its scheduler and MCS policy differ
  from ours. We borrow the distinction between waiting and runnable.
- [FreeBSD sleep queues](https://github.com/freebsd/freebsd-src/blob/main/sys/kern/subr_sleepqueue.c)
  separate a wait channel from selection by the
  [ULE scheduler](https://github.com/freebsd/freebsd-src/blob/main/sys/kern/sched_ule.c).
  Signalling one waiter need not schedule every receiver.
- [Linux v6.12 scheduler](https://github.com/torvalds/linux/blob/v6.12/kernel/sched/core.c#L3656-L3724)
  can delegate activation to the destination via a wake list after
  checking CPU eligibility. NovaOS still needs a separate publication
  and lifetime protocol for this. See the [handoff review](../architecture/HANDOFF.md).

These are design comparisons. No comparative OS benchmark was run.

## Decision

Keep operation 67 exclusive. Offer FIFO blocking receive with task
operation 94. A group begins on an empty queue. The two modes cannot
join one another. The existing one-value pending slot and receive
rights apply to both. Nonblocking receive keeps its existing semantics.

The mailbox owns two indices and the mode. Each waiting task lends one
pair of links from its existing charged record. The task's wait entry
is the membership authority. Indices fit the existing task layout.
There is no new pool, per-tenant reservation or global worker. Neither
push, delivery nor cancellation scans the list. A registration first
validates the mailbox and receive grant, then checks for a pending
value and compatible mode. Invalid calls and incompatible modes do
not mutate links. Registration and wait entry commit under both guards
before the caller parks. The [AP wait transaction](0177-execution-ownership.md)
now retains RUNTIME until the waiter is parked.

Only RUNTIME then TABLE may edit task links. A table-only AP send may
consume a sole supervisor waiter because it has no neighbours and its
reply already has an exclusive deferred slot. With neighbours the AP
drops TABLE and revalidates under the ordinary ordered guards. A sender
removes exactly the head and delivers once. A cancelled task unlinks
before its record or root can be reused. The existing no-progress rule
can remove an interior waiter by slot. Removal of a mailbox wakes every
remaining receiver with TASK_NOT_FOUND before grants are reclaimed.

Calls run in masked trap context. No new cross-CPU wait is introduced.
Close remains linear in waiters plus grants, bounded by live tasks and
grants. It can delay unrelated endpoints under both guards. A stalled
holder can still stop progress. Independent endpoints and bounded
cleanup remain D07 and M182 work. The FIFO orders committed registrations,
not execution across CPUs. It provides no priority inheritance.

## Evidence

Keep the original pressure and CPU gates. Run the separate
[receiver comparison](../measurements/177-receivers.txt) on the same
kernel with the same grants, workload and supervisor observation.
Compare worker CPU during a message-free interval separately from
delivery latency and teardown. Do not use reduced yield traffic as
proof that shared scheduler ownership is fixed.
