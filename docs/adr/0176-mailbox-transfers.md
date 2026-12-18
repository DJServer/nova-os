# M176 — Transfer mailbox words independently of the runtime

The AP yield change removed one call lock from retry loops, but
nonblocking mailbox operations still competed with every scheduler
transaction. Move the mailbox index out of Runtime. One active program
owns the table. Start only with an empty table, after the previous
program retired all tasks and their records. Preserve the existing
program-local handle namespace, dynamic record pages and quota model.

## Ownership

TABLE protects index tails, mailbox and grant pages, pending words and
waiter identities. A transfer holds TABLE through lookup, rights checks,
word mutation and reporting. A task role cannot change until retirement.
The BSP takes its role from the validated trap, and each AP takes the
role bit published with its loan. Recheck live grants on every operation.
Refresh the active root after acquiring TABLE, before reading any object
pages. A retiring task cannot release its execution slot early.

Only the runtime owner may change the object graph, resource charges,
task state or run queues. Such paths acquire RUNTIME then TABLE.
Ordinary transfers never acquire RUNTIME while holding TABLE. Except for the supervisor
reply below, a send to a waiter or a wait without data drops TABLE without consuming or
publishing anything. The regular path reacquires in order and repeats
lookup, rights and readiness checks. This covers intervening destruction,
another receiver and a send racing a wait. A polling AP may abandon
acquisition for recall. A transfer in progress commits once and the
normal timer or return publishes its updated frame.

The table lock still serializes unrelated mailbox handles. Splitting
it requires separate lifetime protection for shared index tails and
grant mappings. There is no claim that mailbox latency is bounded.
Synchronous tracing can extend table hold time. The BSP still validates
task ownership at trap entry. Parking, wakeup and teardown still involve
the scheduler.

## Measurement

Count AP calls completed under TABLE alone, including empty, busy and
denied results. Never interpret this as a count of delivered messages.
For the [yield profile](0176-local-yield.md), subtract these calls from
S before applying the original bounds. Require more table-only calls
than restarts, independently of the yield coverage requirement.

A second wait against an occupied waiter slot returns busy under TABLE
after checking receive permission. An unauthorized task cannot use
the busy result to infer the presence of a waiter. The 1280-worker
profile requires more table-only results than runtime call attempts.
The first experiment missed this case and kept nearly all retry traffic
on the scheduler lock.

## FIFO admission for remaining shared calls

The next experiment exposed starvation of calls that only tried to
enter an empty runtime FIFO. The guest on 8 CPUs stalled after 79 spawns.
At 4 CPUs with the observer the AP call p99 bucket reached 604 ms.
When yields and busy responses no longer poll, repeated dispatch
tickets can leave almost no opportunity to win an empty FIFO.

Reserve one position for an AP call that actually needs the runtime.
A position grants no data access. If recall is already pending, restart
without reserving. If the owner requests recall while the AP waits,
the AP saves the position in its own cell, suspends the unserved call
with the original restart conventions, leaves the user root and publishes
RETURNED. The recalling owner can then finish. At settlement the AP takes
the saved ticket instead of joining the queue again. A guard never crosses
a root switch in this protocol. Each cell is touched only on its CPU
with interrupts masked. The per-cell lock gives exclusive Rust access
without sharing a mutable reference across the switch.

A ticket is consumed exactly once. Dropping a pending ticket without
entering it would stop FIFO progress. No call path may park or acquire
a second runtime ticket between deferral and settlement. The FIFO limits
outstanding positions to MAX_CPUS to avoid live ticket aliasing on wrap.
This is still a shared fallback for task state changes. A descheduled
owner or next ticket holder can still delay progress.

## AP reply to the fixed supervisor

A single active program has one supervisor in fixed slot zero. That
task cannot issue a second wait while the first is pending. An AP can
therefore deliver to this waiter using one completion slot in TABLE,
without polling the runtime. Check the handle, send right and capacity
first. Clearing the waiter and committing the word are one table
operation. A subsequent send can fill the mailbox. Destruction of the
mailbox cannot undo delivery. The saved entry number is only compared
to the task's outstanding wait, never followed as a pointer.

Publish the ready flag before dropping TABLE. Notify an idle BSP
after unlocking. The BSP checks the flag alongside the queues when
preparing to sleep, yielding and deciding to renew a tick. The AP
does not touch the parent's saved frame. The BSP takes the completion
under RUNTIME then TABLE before selecting work. It drops TABLE before
answering the wait via the usual policy and CPU accounting checks.
Even a reply arriving while the parent is being parked must wait for
that transaction to finish. With RUNTIME held, an AP capable of posting
a new reply still has a loan, so the all-blocked fallback cannot
mistake a racing sender for a deadlock.

A retiring supervisor discards a committed reply before touching the
mailbox. Reset checks for a leftover completion. This protocol relies
on the unique, non-migrating program supervisor. Other task slots use
the existing synchronous answer protocol. A transfer still takes the
shared table lock and may wait for serial output.
