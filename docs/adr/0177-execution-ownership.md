# M177 — Ownership of arrivals, waits and recall

Accepted for the AP path. Supersedes the occupancy and early answer
rules in [home wake](0177-local-dispatch.md#publish-a-parked-receiver-to-its-active-home-ap)
and [receiver queues](0177-mailbox-receivers.md).

## Why execution returned to the shared owner

The ready list has a stable record for every task. The ordinary selector
examines a window of 16. Using that window as an admission limit sent
a seventeenth eligible arrival to shared placement. Placement pressure
could then end the resident dispatch sequence even though the AP still
owned ready work. Counting only shared work also made a loaded AP look
empty. Separately, a blocking AP receive acquired RUNTIME to register
the waiter and again to return its loan. A sender between those steps
needed a second representation of the reply.

## Ownership and commit

The creating or answering CPU holds RUNTIME through admission. Finish
identity, root, authority, output, accounting and grant changes first.
After publication an AP may immediately claim the frame. No fallible
creator work may require rollback after this point. Activation of a
pending package uses the same boundary. A caller that must still edit
the address space keeps shared ownership.

Count local loans when comparing eligible CPUs. Only a live AP owner
with a nonempty ledger can receive a direct publication. Keep shared
placement for an idle refill, shared work on that CPU, guarantees,
restricted accounting paths, a closed period, BSP placement or a
failed root, payer or policy check. The unchanged charge domain pays.
The task receives no new authority. Reuse its existing record and
local queue link. Selection still ranks up to 16 entries. Cancellation
or policy withdrawal must reclaim the loan and remove the link before
task reuse. This does not establish a starvation bound for unequal
weights. A remote publisher can contend on the destination queue.

AP timer, yield and eligible table operations keep their trap path.
With interrupts masked, slow control and exit transfer the saved
context to the AP kernel stack while its task root remains pinned.
A blocking receive links the waiter under RUNTIME then TABLE. Release
TABLE, finish service, leave the user root, unpin, release execution,
consume the loan and save the parked frame before releasing RUNTIME.
A sender requiring lifecycle access now sees either a pre-registration
mailbox or the parked receiver. A table-only supervisor delivery still
uses its own deferred channel. Failed receives retain the current
execution. Period rollover and refill can extend the shared hold.

If recall precedes reservation, restart without a ticket. If it follows
reservation while queued, the same AP carries a single-use ticket on
its stack. Restart the unserved trap, leave the root and publish return
before waiting for entry. This lets the recalling holder finish. Refresh
object mappings under the guard and settle before another user entry.
No CPU-indexed storage or lock protects pending tickets. This ordering
relies on the unserved control trap being unable to switch directly to
a successor during departure.

## Remaining dependencies

No new guard ordering. Admission checks the serving CPU set and uses
one existing destination queue. Registration and loan consumption
operate on one task. The existing rollover and refill paths may visit
other records. RUNTIME still protects lifecycle, accounting transitions,
shared selection and recall. A stopped holder or ticket owner can
still prevent shared progress. Never recycle its pins on timeout.
D01 remains with scheduler work in M177 and D02 with recall and
quiescence in M179/M181. The remaining counterexample is an otherwise
ready BSP losing its detached queue to an unrelated mutating entrant
through RuntimeSlot::synchronized. Independent local hits do not
establish independent fallback.

See [local evidence](../measurements/177-admission.txt).

## Retain BSP ownership during AP data transfers

In 9d4eff8 a miss in the TABLE fast path unconditionally called
RuntimeSlot::synchronized. That drained the BSP queue even when an
unrelated AP only registered a wait. The next cooperative switch then
had to recover its successor from shared placement.

Only the four mailbox data operations may use the new exception.
The masked AP holds RUNTIME, which stabilizes membership while PAIR
can still rotate. The caller is lent and waiter links name blocked
tasks. Neither can be detached. Rights, payer, root departure,
cancellation and reuse follow the same transaction as above. A
successful send publishes through the existing ready masks. The next
BSP decision checks competition. No current BSP identity is read.

After parking, recheck the period before refill. Restore before a
rollover. Admission already excludes deferred writes and a writer
must withdraw before creating one. An immediate reply performs no
refill or rollover. Object edits, heap and domain calls still withdraw.
There is no new acquisition edge, queue or remote acknowledgement.
The AP still needs RUNTIME for wait registration and TABLE for links.
The change removes a forced BSP withdrawal, with no guarantee of a
subsequent local hit if another event intervenes.
