# ADR 0180 — Independent mailbox endpoints

First slice of M180. Replaces the single mailbox lock in
[receiver queues](0177-mailbox-receivers.md) and adds a path beside the
[wait transaction](0177-execution-ownership.md).

## Why exchange did not scale

[Equal work](../measurements/177-holder-work.txt) showed no gain from more
CPUs. A blocking receive took RUNTIME to park the task and the answering
send took it again to queue it. Removing those two left TABLE, one lock for
all mailboxes, held for 68% of the exchange on eight vCPUs.

## Park without the scheduler

A task that waits keeps its loan record. The loan enters PARKED instead of
returning to the runtime, which still records the task as lent.

- **Owner.** The AP that ran the task saves the context, leaves the root,
  drops the pin and the execution claim, and only then publishes PARKED. It
  registers the waiter and does all this under the mailbox's endpoint.
- **Commit.** One compare-exchange leaves PARKED. A sender that holds the
  endpoint moves it to ANSWERING and queues the task on the AP that parked
  it. A runtime owner moves it to FREE and turns it into an ordinary parked
  record. The loser retries through the runtime.
- **Authority and payer.** Rights are checked under the endpoint. The payer
  does not change. The AP validates policy, budget and CPU set again when it
  claims the task.
- **Refusal.** The sender restores PARKED and takes the runtime path when
  guaranteed work waits, the payer has a reservation, a limit or another
  weight, the period expired or the CPU set changed. It has changed nothing
  by then. An AP with parked tasks never becomes the runtime observer, which
  would not serve them.
- **Recall.** Cancellation, a policy change and mailbox removal reclaim the
  record under RUNTIME as before. A parked loan needs no remote reply.

An AP takes this path only for a local loan with no shared work placed for
it, no guaranteed work, no recall, an open period and nothing to steal. In
every other case the runtime transaction still refills and settles.

## Placement

An answered task joins the AP that parked it. If that AP computes and some
CPU idles, the runtime places the task instead. An AP counts as computing
from a timer stop until its next local wait. A wrong guess delays the task
by at most the running slice. The supervisor on the BSP always uses the
runtime, because the BSP helps with shared queues but not with local ones.

## Endpoints

Sixty-four locks replace TABLE on the transfer path. An entry uses the lock
of its number modulo 64, so two mailboxes share one only by collision, for
one bounded transfer. TABLE remains for the index and only runtime owners
take it. The order is RUNTIME, TABLE, endpoint, run queue. Nobody holds two
endpoints or waits for RUNTIME under one.

The runtime owner changes handle, creator, domain and grants, and holds the
endpoint meanwhile. Either guard is enough to read them. The pending value
and the waiters belong to the endpoint alone.

A transfer finds its entry through a hint table indexed by the handle. The
owner publishes the hint after the record and clears it under the endpoint
before the unmap. A hint that still names the entry under its endpoint
therefore proves that the record is mapped. A miss uses the runtime.

## Lost wake

RUNTIME used to exclude a direct queue insertion while its holder took an
AP's idle announcement. Without it the first version stopped a four-vCPU
guest: the sender found no announcement, the holder put it back and the AP
slept beside its work. A holder that takes or returns an announcement now
looks at the local queue afterwards and wakes the AP. The host test
`a_direct_answer_never_leaves_its_ap_asleep` explores every interleaving
and fails without that check.

## Idle decision

The BSP ends a wait with empty when no task can run. Parked loans do not
count as running. The last running task can answer the supervisor and park
between two reads of the BSP, which panicked a guest that destroyed domains
during an exchange. Two rules make the decision exact. A scan of the per-AP
counts is valid only if their change numbers match before and after. The BSP
looks for a reply again after the scan found nothing running. Nothing can
run or answer from then on, because every sender would be running.

## Small machines

The first version was about 10% slower on one and two vCPUs. An exact
count of kernel instructions named two causes.

- Every record address derived the object layout from the frame count
  again, about 90 times per system call and a fifth of all kernel
  instructions. Endpoints added more such addresses. The BSP now publishes
  the layout's units once, and a reader loads them.
- The BSP tried each call under the endpoint first and repeated it with the
  runtime when it met a waiter or an empty mailbox. A program without APs
  keeps its runtime private to the BSP and has no lock to avoid, so its
  calls now go to the runtime directly. The rights checks are the same.

With both changes one vCPU spends fewer instructions on an exchange than
the shared table did with the same layout change. Two vCPUs are level.
See the [measurements](../measurements/180-small-machines.txt).

## Limits

- The runtime still serves waiter groups, reserved, limited or weighted
  payers, tasks on the BSP and every transfer of a machine with one AP that
  has shared work.
- On one and two vCPUs exchange gains nothing from endpoints. See
  [small machines](#small-machines).
- A stopped endpoint holder blocks the mailboxes that share its lock and a
  runtime owner that needs one of them.
- The end of a wait when every task waits can take up to one 10 ms tick,
  since the last parking AP does not wake the BSP.
- No hardware run and no independent review.
