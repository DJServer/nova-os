# M177 — Keep preempted tasks visible to local ranking

## Counterexample

The b202083 timer probe runs 12 weighted and eight default-weight
CPU-bound workers. Each domain also contains 19 mailbox peers. The
exclusive waiter owns the receive slot. Unsuccessful peers yield.
A positive domain delta can consist entirely of short polling calls.

Under a single FIFO, a timer return behind 16 or more voluntary returns
cannot participate in the next comparison, even with the lowest charged
time per weight. A long queue can take multiple accounting periods to
traverse. Meanwhile a weighted CPU-bound worker returns to the shared
band at every expiry and competes there immediately. Comparing only
the local head window against the shared candidate misses this case.
Moving the shared winner to the head once also loses the distinction
on the next local requeue.

## Decision

Keep two FIFO chains under the existing per-CPU queue guard. Both
share a single membership mask, length, capacity and intrusive link
per task. Newly runnable and cooperative tasks enter one chain.
Timer returns enter the other. Compare up to 16 candidates per chain,
then compare the two winners using the same ancestor-aware spare CPU
per weight. On equal rank prefer the opposite chain from the last
successful pop. Within each chain keep FIFO order on ties. Inspection,
failed claim selection and cancellation do not spend a tie turn.
Plain steals alternate available heads. Shared queues use only the
ordinary chain.

The running CPU records preemption on the task's stable execution
clock. This placement hint survives BSP handoff, AP recall and migration.
A completed yielding departure, parking or clock reuse clears it.
The masked AP can requeue its just-departed task directly based on
the trap cause. Republishing a loan reads the hint before linking.
A clock observation confers no ownership or authority. The charge
domain, limits, guarantee checks, weighted admission restrictions and
claim and pin sequence remain unchanged.

Publication under the queue guard commits exactly one linked slot.
Either selection or withdrawal owns the unlink. No access to a linked
frame is allowed by its former owner. Claim and pin failures still
return through settlement. A stalled owner prevents its own queue
from progressing while holding the guard. There is no new wait for
another CPU or a new global lock. The maximum ranking cost rises to
32 candidates and one cross-chain comparison under the existing guard.
A queue with one populated chain retains a single ranking scan.
The original 24-byte clock layout assertion still holds.

## Limits

The timer test checks aggregate service for a domain over a second.
It cannot guarantee a minimum for a particular worker, exact shares
or progress for arbitrarily many runnable payers. Compare with the
separate weight reversal and guarantee checks. The original zero-ticket
dispatch assertions and shared fallback rules still apply.
