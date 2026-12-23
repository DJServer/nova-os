# ADR 0177 — Local dispatch boundaries

Status: incremental. M177 remains open.

The BSP cannot keep a reference into a reclaimable task page between
interrupts. Allocate one execution clock per configured task slot after
the scheduler account array and before the two link arrays. This costs
24 bytes per slot before page rounding. The frame probe independently
checks the resulting allocation. Private clocks cover unpublished spaces.
Attach a published clock before enqueue, after the previous occupant
has ceased executing. Reinitialize its totals and domain on reuse.
An execution claim keeps the slot live and serializes charging. APs and
the BSP use the same clock across handoffs.

The BSP can renew an uncontested slice for fixed slots, pinned desktop
children and dynamic tasks on a uniprocessor. AP slots are contiguous
and registered before user execution. Hotplug would require a new
publication protocol. Preserve the deadline recheck, limits, pending
mailbox replies, deferred writes and idle AP balancing checks. An
ordinary migratable child on SMP still enters shared placement.

On APs, use the same peer mask as ordinary stealing to decide whether
placed work warrants interrupting local rotation or probing at idle.
Always consider the local queue even during ownership changes. Never
use the snapshot to authorize execution. Recall, admission, final CPU
checks and the global guarantee veto remain in force. A concurrent
arrival can require a subsequent wake or tick.

The next transition must move saved contexts and execution residency
together. Moving a queue head alone would let the observer see a running
task still queued, or allow retirement during a root switch. Require
zero measured attempts through a switch between distinct runnable
tasks before closing local dispatch.

## BSP-owned programs

Choose the storage owner at program start, while no old task survives.
A single CPU can own the program if no observer is enabled and either
there are no APs or the program uses fixed slots or pinned desktop
children only. Keep a separate BSP cell for the entire program and
disable lending there, including future arrivals. AP settlement and
observation have no route to that cell. Its extra static RuntimeSlot
costs kernel memory even when the shared slot is active. The two
slots never contain live programs at the same time.

The BSP masks interrupts, takes an exclusive checked borrow, selects,
requeues, claims execution and changes roots before dropping the borrow.
No guard spans user execution. The same accounting, service, mailbox
table and retirement code still runs. A mailbox lifecycle operation
identifies the BSP directly in private mode. Shared mode still takes
the CPU identity from the runtime owner. Release the borrow before
waking another CPU or idling. Keep startup's shared absence check to
catch accidental overlap with a previous shared program.

Checking a queue-empty bit or counting outstanding loans would be
insufficient to change ownership mid-program. Another CPU can already
be entering settlement. Sharing a reference to a slot across that
boundary would also invalidate the private borrowing rule. New program
kinds with APs default to shared access. Hotplug, enabling observation
mid-program or changing pins requires a new transfer protocol.

The scheduler probe checks different tasks and unchanged BSP attempt
counts through selection and activation. Host checks validate alternating
roots, user instruction pointers and AP startup on both 1 and 4 vCPUs.
Serial console probes also check local yield transitions. Mixed tenant
programs with AP execution still need an independently owned BSP queue.

## Commit before waking

A blocking call now hands off to an already activated frame or an
idle BSP on the kernel root. Keep the selection guard until CR3, pins
and execution claims agree. Do not return a detached slot number to
a caller that must reacquire the guard to activate it. For mailbox
waits, release the table guard before selection can drain a reply or
break a wait. The scheduling guard still protects the parked context.
A reply committed between these steps remains in the table until the
scheduler drains it. Send IPIs and halt after releasing the guard.

A four-CPU regression recorded 147 HLT returns and 146 interrupts.
Adding a PAUSE before CLI still gave 134 returns and 132 interrupts.
Keep the original HAL sequence and raw counts. When no gate ran,
poll for at most 65,536 interrupt windows. After the initial 64 windows
also stop on runnable work or one PIT interval since recovery began.
Without a calibrated TSC, stop after the initial windows. Report a
late IRQ only when a real gate counter advances. Late IRQs are already
included in the gate totals. Never add them again. This recovery may
spend CPU while idle. It cannot establish the cause of a virtual HLT
return or guarantee that every return has a matching IRQ.

## Reuse a quota-only idle decision

The scheduler records the current CPU period start only if no task is
lent and at least one task is throttled. The BSP can reuse this decision
after a real PIT tick while all shared queues and the pending reply are
empty, no deferred disk write needs attention, and the same calibrated
period remains open. An elapsed or changed period, absent time source
or possible work requires a fresh decision. The stamp detects a change
and does not authorize reading ledger rows during rollover.

Never repeat the old AP offers. Do not reuse a decision with outstanding
loans. The final lent task may park without enqueueing anything, which
can require breaking a wait. Check the BSP attempt counter on each
reused decision in dispatch-check builds and compare the reported count
with actual quota-only PIT ticks in the four-CPU domain test.

## Revoking a dispatch on cancellation

Do not leave a live AP loan between publishing a cancelled child and
reclaiming the task. The AP exit path expects a running child and can
otherwise race completion against cancellation. Revalidate the state
after draining descendants. If the AP already completed, keep that
result. Otherwise hold scheduler ownership through recall, release
and collection. Close the detached stream after unlocking. The BSP
restores its caller's root as before.

After the only spawning parent exits, snapshot populated child slot
indices rather than reserving a ticket per possible slot. No AP can
create a replacement. Revalidate each index on use. Keep one guard
per child to let unrelated APs make progress between retirements.
The snapshot is a bounded bitmap of indices without object pointers.
This still serializes resource release and some diagnostic output.

## Publish idle before releasing ownership

The domains run later reported 137 halts with 136 interrupts. One
initially unconfirmed halt remained unresolved. Publishing idle after
releasing scheduler ownership also left a window where the final AP
could park without queuing a task and fail to see an idle BSP. This is
a separate ordering issue. Publish idle after dropping the outgoing
execution claim and before releasing scheduler ownership. Retain the
mark through intermediate quota ticks. Notify APs only after unlocking.

Supersede the recovery bound above with two PIT intervals including
delivery slack, still capped at 65,536 polls and stopping after the
initial windows on BSP work. AP-only placement does not imply that
the BSP received an interrupt. Neither change proves the cause of
the unexplained returns. The aggregate gate remains unchanged.

## Bounded BSP rotation during AP loans

After shared selection from the supervisor to an ordinary worker,
withdraw the sole waiting BSP context if AP loans exist. Move both
address spaces into one BSP-owned pair. Keep the running context in
the trap frame. The waiting context, authority, slot and yield identity
travel with the pair. No task-page reference escapes scheduler ownership.

Only the BSP switches the pair. Shared entrants acquire scheduler
ownership, refresh object mappings, then withdraw the pair before
examining task records. Restore in place to avoid copying the pair onto
a 16 KiB AP stack. The active bit is a hint. The pair lock serializes
withdrawal with CR3 changes, trap identity, pin and execution transfer.
The switch never requests scheduler ownership with this lock held.
A reader may force a withdrawal, including a diagnostic observer.

The supervisor belongs to SYSTEM. Its permanent reservation makes a
default-weight-only test on both members reject every selection. Allow
voluntary yield and recheck entitlement after charging a timer tick.
Only compare spare service when neither member is entitled. Close the
rotation after two switches so ordinary placement can reconsider the
worker. This deliberately limits migration delay while ownership of
runnable contexts is still split. Period rollover and policy writers
first withdraw the pair. Dedicated CPU sets and benchmark accounting
remain on the existing path.

## Preserve BSP ownership across diagnostic reads

Supersede withdrawal on the AP observer path. Its runtime guard keeps
membership fixed. The full queue scan checks the detached records as
absent from shared queues. Then a short pair lock validates both roots,
exclusive execution, the identity of the original selection, turn parity
and the waiting user context. Include two live tasks and one runnable
task in the view. Local switches need not stop during the scan because
they cannot change these counts. The observer still takes a runtime
ticket. Later exceptions include open-period settlement and
[AP mailbox transfers](0177-execution-ownership.md#retain-bsp-ownership-during-ap-data-transfers).

## Reconsider detached work by elapsed time

Supersede the two-turn policy. A successful admission timestamps the
pair once. On each yield or PIT tick reject a new local switch if
elapsed time reaches the existing 4 ms AP quantum. Clock failure or a
backwards sample forces reconsideration. This bounds the admission
decision, not guest wall time between interrupts. A switch cannot
extend its own deadline. The shorter remaining CPU period, entitlement,
weight, deferred writes and mailbox tests still apply. Charge each
space's original domain across the common D16 transfer boundary.
The running and waiting continuations remain exclusive until withdrawal.
No new right, reference, remote wait or lock edge is introduced.

An AP settling a return may retain a published pair if the CPU period
is still open under the scheduler guard. It touches loan records and
queued contexts only. A detached slot has neither a loan nor queue
membership. Collection, recall of staged offers and refill cannot select
it. The guard prevents slot reuse, retirement, policy change and
rollover during settlement. A period expiring after the sample is
handled at the next scheduling check just as after a no-op roll.
A returned syscall can publish a BSP restart. Check both shared bands
on **all** CPUs before another local turn. A racing enqueue can miss
one decision and remains visible at the next trap. Withdrawal still
serializes with the whole switch under PAIR. If an AP stalls holding
the guard, local turns can continue only to the next fallback. D01
remains open until shared placement and refill are gone.

## Retain a winning timer owner

When no external work is pending, a PIT tick can charge the running
member and decide to stay under PAIR. The worker admission check
excludes a guarantee on its entire path. Only SYSTEM can therefore
win on entitlement. Without entitlement preserve the same strict
weight comparison as shared selection. Recheck the open period after
charging. Retention has no transfer, cancellation, new pin, publication
or deadline reset. A queued restart racing the decision is visible at
the next trap. The existing placement bound and withdrawal rules apply.

In lock-profile the BSP counts complete yield and timer paths. Each
scope samples the CPU's monotonic runtime attempts after checking that
the trap prefix made none. Its exit sample survives nested idle
baseline resets. Include failed probes and repeat acquisitions. Record
zero-attempt decisions, positive-attempt decisions and total attempts
separately by trap. No other CPU updates that BSP row. Reset before
entering the program and read after it ends with interrupts masked.

## Placement after consecutive AP restarts

A worker that repeatedly needs BSP-only operations can return to the
same pair almost immediately after migration. For example, TASK_CLOCK
runs on the BSP in this revision. A return reports a restart, not the
reason or the amount of useful work. Do not infer that every migration
is wasted or special-case a probe operation.

Keep two booleans per task under scheduler ownership. At collection
or recall the validated loan's restart flag replaces the preceding
sample and the conjunction of both samples replaces the pending hint.
A non-restarting result, including an unused offer, clears both.
After all fallible admission checks, consume the hint once. Publish
the chosen interval with the pair, still under the shared guard.
Only an otherwise eligible unlimited worker can get two AP quanta
(8 ms) instead of one. No in-place deadline extension. This is a
placement preference, not extra CPU credit. The worker can be delayed
up to one extra quantum before it becomes available for parallel
execution. A long interrupt gap can still delay the next check.

Both shared bands, supervisor replies, period, deferred work, entitlement
and weight are checked on every decision. A competing arrival or a
policy writer retains its existing escape. Payer, authority, claim and
root lifetime are unchanged. Before admission failure leaves the hint
intact. After publication withdrawal discards the window. Cancellation
uses the normal withdrawal and loan drain. Recreating the slot constructs
fresh history. This introduces no allocation, wait or new lock edge and
does constant work with interrupts masked. A stalled runtime owner
still prevents shared fallback. D01 remains open. Revisit this preference
when M179 can transfer work directly between independent owners.

## Deliver an AP restart directly to the running supervisor's BSP queue

During shared settlement the AP has consumed an exclusive returned
loan. Its root departure and claim release precede publication. The
first prototype put a BSP-bound continuation on the shared queue and
removed it again during the same transaction. A polling BSP could see
the queue bit, request the runtime and withdraw the offer before the
first turn. Only five of 492 offers reached the worker on four CPUs
without the observer. Preserve those results for comparison.

Choose one destination before publishing any work. With the existing
scheduler guard and interrupts masked, require the live SYSTEM
supervisor as current owner, its execution claim and BSP pin, an
unblocked continuation, no existing pair and empty shared bands.
Check the usual program, loan, pending write, reply, affinity, ordinary
worker and period conditions. A rejected offer takes the original
placement path without losing the continuation. A returned worker
must have no pin or execution owner. A stopped AP or reserved ticket
can still prevent settlement. No remote acknowledgement or new lock
order is required to publish the pair.

Under PAIR move both spaces and the worker frame into detached storage.
Keep the supervisor running and leave its trap frame on its own CPU.
ACTIVE publishes membership. The frozen runtime current field names
the initial owner, which can now be either member. The AP does not
load a new BSP root, write the BSP trap identity or sample the BSP
placement start. Only the BSP starts the admission window on its first
decision. The pending restart is already BSP-bound during this delay.
Recheck both shared bands and policy on each turn. Continue settlement
only on disjoint loans and queues, as with open-period settlement.

A successful first switch transfers execution and pins under PAIR and
commits the offer. The worker retains its own authority and CPU payer.
A writer withdrawing before that switch restores the worker with its
restart bit intact, so another AP cannot steal it. Withdrawal after
commit clears the bit and restores the latest owner and one waiter.
The shared guard freezes slot reuse throughout collection. Once detached,
all retirement and policy changes must withdraw before they can touch
either record. No task page pointer survives admission. A generation
protocol for cross-guard migration remains M179 work.

This removes the BSP's second selection transaction for accepted offers.
The AP still settles under RUNTIME. Period expiry, migration and other
runnable competitors still use shared arbitration. D01 stays open.

## Same-payer BSP queue and service placement

This revises the two-member bound and the unconditional placement
expiry above. Preserve the two head slots (worker and SYSTEM supervisor)
and accept up to LANES - 1 more returned workers. Only AP settlement
holding RUNTIME may append a consumed restart to an active admission.
Require an empty shared queue, no deferred writes, the same program
and the ordinary head worker's payer. Preserve the worker's authority,
identity, space and frame. A full queue does not touch the task. Use
the existing shared restart path on rejection. Capacity follows the
AP batch size, independent of the number of enabled CPUs.

PAIR protects the head, backlog and metadata. Publish the first head
with ACTIVE release. Append commits inside PAIR. No remote acknowledgement
is required. The BSP switches with IRQs masked, pins the destination,
changes CR3 and releases the outgoing claim before moving its frame
and space to the tail. A timer awarding another worker turn to the same
payer takes the oldest peer directly, preserving the supervisor frame.
A voluntary worker yield still selects the supervisor and advances the
worker head. A peer switch increments the turn count without toggling
the running index. No new lock edge, allocation or remote wait occurs.

First execution consumes each restart independently. A writer under
RUNTIME takes PAIR to restore the latest running slot and drain all
waiters in place before cancellation, migration, reclamation or slot
reuse. Preserve every unstarted restart. A snapshot checks the actual
running pin, detached identities, saved frames and turn parity under
PAIR. Publication and rotation are constant work. Drain and inspection
visit at most nine members. A stopped PAIR owner can still block a
writer. D02 remains open. Keep member slots permanent to avoid large
temporary copies on AP stacks.

For one worker, two consecutive completed worker turns using successful
BSP services permit local reconsideration of an 8 ms placement. The BSP
clears its advisory bit on worker entry. Calls within one turn provide
only one vote. Consume evidence once and reject a skipped window, clock
regression or queued peer. Recheck shared pressure, deferred work and
both domains' accounting eligibility. Placement changes neither the
accounting period nor the payer. Service-heavy workers may stay through
multiple windows. Mixed payers and shared contention still need D01 work.

## Renewing a stable FIFO

Extend local reconsideration to both window sizes for two or more
workers. Under PAIR, reset the consecutive service count on append,
a turn without successful BSP service, or an expiry decision. With N
workers, every completed worker turn advances the FIFO by one, even on
a direct peer timer switch. Consequently 2N consecutive completions
since reset cover each worker twice. Count completed turns only. A
busy supervisor and repeated syscalls by one worker cannot authorize
renewal. The previous single-worker restriction, skipped-window check
and shared pressure checks remain. This changes no lock edges, execution
claims, charges, withdrawal or accounting deadlines. A writer may still
take PAIR and withdraw immediately. No member scan is needed.

## Attributing remaining shared dispatch

A profile-only per-trap value records selection while the scheduler
guard stabilizes the owner and period. The BSP alone publishes counts
at trap completion with interrupts masked, after any idle retries.
There is no reference into a task or lock acquisition in the reporter.
Reset between programs and reconcile every counted attempt against
the independent path totals. The counters never affect scheduling.
See [layout](../TESTING.md#shared-dispatch-outcomes). Changes to code
layout and counter overhead can affect profile timing.

## One transaction for ordinary BSP requeue

The [outcome profile](../measurements/177-shared.txt) found that the
BSP published work, woke APs and then entered RUNTIME again to choose
a replacement. Keep the first replacement or idle decision in the
original transaction only for an ordinary path (no ancestor limit,
non-default weight or guarantee). When eligible, first reload the
kernel root, unpin the user root, clear trap identity and release the
BSP execution claim. The final execution charge is visible before
placement checks the limit. Only the saved frame is in transit, still
under scheduler ownership. It retains its authority and payer.

Use the existing take_or_idle selection, including rollover, runnable
selection, lending, steal and idle publication. A rejected AP placement
leaves the current owner untouched. An unaccepted queued task stays
subject to the same queue, throttle and cancellation rules. The BSP
may select it again. No allocation, remote wait or extra acquisition
edge is introduced. The same guard now covers one additional selection
pass and its existing period work, while removing the preliminary lend
pass. A pending BSP task can win before lending. A genuine idle return
can still need another ticket. Wake APs only after dropping the guard.
D02 and D03 still cover peer stalls and period work.

The unrestricted experiment missed guaranteed AP renewal on the only
AP in three of three 2-CPU demand runs. The guest still exited 59 and
met aggregate CPU service, which alone would hide the lost coverage.
Preserve separate lend, wake and reselection for policy-sensitive work
and throttling using Next::Requeue. This gives a peer an opportunity to
settle before BSP stealing. Do not infer a particular race from counts
alone. M178 owns policy-sensitive scheduling and M179 owns migration.

## Last AP return

Removing a returned loan happens before restart placement. Requiring
another outstanding loan at publication made the fate of the last
restart depend on unrelated AP work. Allow a consumed AP restart to
publish even when loan accounting is now empty. Preserve the loan
requirement for a fresh BSP selection, where placement still needs
to distinguish shared work. No private BSP program can return a loan.

The guard still protects the program and task generation. Execution
claim, root pin and the idle mark are independent of the loan count.
Require the same running supervisor, ordinary worker ancestry, live
period and absence of pending work as for other direct offers. A
failed admission uses shared placement. A writer restores every
detached member under PAIR before teardown, even with no outstanding
loans. No peer needs to remain active to accept or withdraw the offer.
There is no new acquisition edge, wait or charge. Only the profile
build samples remaining loans for the subset counter.

## Separate ordinary payers on the BSP

Supersede the same-payer restriction and the consecutive-count proof.
The AP checks the new payer's ancestry under RUNTIME before appending.
Every worker must have default weights and no caps or guarantees on
the entire charged path. The dedicated-set exclusion still applies.
Any policy writer first withdraws the queue. Keep the same supervisor,
capacity and restart rollback rules. No task borrows another's grants,
execution claim, service credit or account. Root and role change with
the selected continuation.

Honor the initial primary offer first. Subsequently prefer the worker
with lower weighted spare usage where the paths diverge, retaining FIFO
on ties. Use the same comparison as ordinary shared selection. A
supervisor turn may select a better-ranked waiter ahead of the current
head. Exchange its saved frame and metadata together after the switch.
On a worker tick, charge before ranking queued peers. Select a direct
peer only when the supervisor lacks entitlement, the peer outranks
the supervisor and the outgoing worker does not outrank the peer.
A worker yield still selects the supervisor. Renewals cannot postpone
a policy change, shared arrival or period boundary.

Order can now repeat a worker. Record completed BSP service by a stable
ordinal on each member. One byte records first turns and another records
second turns. A failed service turn, append or expiry consumes all votes.
Every live ordinal must have two votes to renew. Check the ordinal set
with the execution claims during inspection. Reuse ordinals only on
withdrawal. Retain all existing pin and claim checks.

No new acquisition edge. PAIR may cover at most seven queued workers,
six adjacent exchanges to promote the first best waiter and one head
exchange. The same-payer case skips ordering. AP publication remains
constant queue work plus ancestry validation. Existing D01 shared
placement and D02 stopped-owner dependencies remain.

## Dispatch beside busy APs

The shared ordinary band includes both local and remote placements.
An ordinary task queued for a busy AP is not itself a BSP replacement.
Classify placement from the ordinary CPU mask, the guaranteed band,
pending mailbox reply and deferred writes. If an AP can accept shared
ordinary work, let shared lending reconsider it. Otherwise busy owners
can service their own queues while the BSP switches locally. Do not
extend an expired window across remote pressure. An enqueue racing this
advisory snapshot remains eligible at the next trap. No queue ownership
or access right transfers on the strength of a mask read.

Separate weighted placement from reserved placement. A task whose
ancestry has no guarantee or cap may finish requeue and select a
replacement in one transaction, even if its weight is nondefault.
Continue to compare sibling usage by weight during selection. Keep
the existing stricter default-weight rule for AP local rings and the
supervisor queue. A cap, guarantee or throttled request retains the
separate wake-and-reselect path. The two-CPU guarantee counterexample
above still applies.

## Two workers after a voluntary handoff

When an unreserved dynamic worker voluntarily yields with no immediate
BSP replacement, handoff can select another worker while the supervisor
waits. After the first selection, one more steal through the existing
policy path can furnish a local peer. Require active remote pressure,
no dedicated CPUs and two uncapped workers without guarantees on their
charged paths. A failed second selection keeps the first decision.
Requeue an ineligible or displaced candidate under the guard. The AP
idle mask is advisory and is checked again before each local turn.
The original selection already excluded queued BSP work.

RUNTIME protects both slots through admission. Publish under PAIR with
the first worker already running and pinned. Move each identity, space,
role and the waiting frame into the permanent heads. The BSP owns the
running frame. No additional AP offer can append to a worker-only pair.
Each yield transfers execution to the peer. A timer first charges the
current payer and uses the existing entitlement and relative-weight
checks. Each switch verifies the runtime attempt baseline, installs the
new root and releases the old pin and claim at the same charge boundary
as supervised dispatch. Do not renew the one-quantum window. Idle AP
refill, new BSP or guaranteed work, replies, deferred writes and period
expiry still require shared consideration.

A writer restores the actual running worker and queues the other one
before modifying either task. The observer checks both live child
identities and the execution pins even without a supervisor in PAIR.
The second steal can visit the normal bounded victim set and scan past
throttled tasks up to the live queue population. No extra acquisition
edge or wait for a remote acknowledgement occurs. D01 still covers
initial admission and expiry. D02 still covers a stalled guard owner.

Reject the experiment that admitted peers after arbitrary steals. With
two CPUs, retaining an extra worker on idle entry reduced the service
share of the heavier domain below the existing threshold on all three
fixed-work tests. Require a voluntary yield before reserving a peer.
Keep the weight checks and test threshold unchanged.

## One AP peer turn under placement pressure

Previously any stealable placement interrupted an AP local queue, even
when two ordinary workers were already resident. After a successful
local start from the AP loop, permit one voluntary handoff to a distinct
local slot while placement is visible. Use the ordinary 16-entry ranking
and leave the winner linked if it is the outgoing slot. This applies to
own and stealable placement. Idle APs, a waiting BSP, guarantees, timer
expiry and recall veto this exception. Idle and placement samples are
advisory and do not authorize a task. A later arrival can wait for the
next scheduling decision. Under continuous placement pressure a further
departure returns to shared selection. A task may still retain the
remainder of its original slice under existing same-task rules.

Each AP owns one bit while interrupts are masked. Arm only after the
local start has claimed execution and pinned its root. Consume on the
successful competing handoff before user entry. A failed claim or pin
uses normal return and settlement, without charging a successful handoff.
No context reference survives publication. A subsequent local start
overwrites the bit, so teardown needs no additional drain. No new lock,
remote probe or wait is required. An AP stopped with a running context
still prevents its reclamation. Another CPU can recall queued work.
The original task authority and CPU payer follow each context.

Unbounded rotation would starve shared arrivals. This limited exception
keeps shared refill on the path and cannot close D01. Profile builds
assert no runtime ticket between trap entry and local resume and bound
competing yields by queue switches, direct yields and fresh starts.

## Weighted AP workers after voluntary yield

Amend the default-weight restriction in [ADR 0176](0176-task-queues.md).
A completed TASK_YIELD may publish an unreserved worker with a nondefault
ancestor weight to the same AP local queue. Never admit such a worker on
initial placement or a timer return. A timer ending its local slice returns
it through STOPPED and ordinary placement. Existing uncontested one-shot
renewals before departure remain possible. The placement decision cannot
rely on the user program continuing to cooperate.

Rank up to 16 linked records by relative sibling spare service. A queued
worker carries its own payer and space until successful unlink or recall.
Both a local requeue after unpin and a runtime publication after collecting
a bank record use the completed yield as evidence. Initial placement has
no such evidence. Classify the full non-root path again before user entry.
An empty path, any guarantee or finite limit vetoes local execution.
A policy writer updates accounts then recalls affected loans before
acknowledgement. The class is advisory during the update. It neither
replaces recall nor grants authority. Failed admission keeps the ordinary
return path, failed claim or pin uses existing rollback. No extra guards,
remote waits, retained pointers or storage lifetimes are introduced.
Only the owning AP increments its profile cell after successful pinning.
Reset and aggregation use the existing program quiescence boundary.

The alternative of also admitting weighted spinners on placement and
timer returns stranded heavy tasks in local queues. Five fixed-work
cases fell below two thirds despite successful pressure profiles.
Keep the placement opportunity for CPU-bound work. Voluntary admission
does not guarantee a precise share for all mixed populations. The
current bound on bypass under shared pressure remains one peer yield.

## Idle delivery after publication

A scheduler halt returned without a recorded gate three times in
one four-CPU guest. The aggregate check failed with 125 halts and
123 gates. An AP can publish work and only then send an interrupt.
Immediately dropping the idle flag when the queue becomes visible can
exclude a later gate from the idle counts. This is a possible ordering,
not an established explanation of all unconfirmed halts.

After an unconfirmed return, remember the first observation of BSP
work on the BSP stack. Give delivery up to another millisecond from
that observation within the original two-tick and 65536-poll bounds.
The initial 64 polls remain the fallback without calibration. Polling
temporarily enables interrupts under the same gate contract as HLT.
No peer acknowledgement or lock is required. Seeing work never counts
as a wakeup. The BSP can retry shared selection even if no gate runs.
The additional latency to ready work is a cost, especially in emulation.
TSC bounds cannot bound host scheduling delay. The BSP counts gates
during this extra opportunity separately within late interrupts and
resets the counters at the existing quiescent program boundary.

The host still requires actual interrupt totals to cover completed
halts. Also require the nested counts after ready, late, unconfirmed
and total to be nondecreasing in that order. Other gates in the same
run can mask individual unmatched returns. Retain those observations
for M179 even when the aggregate test passes.

## Profile the BSP destination after a handoff

A shared handoff counter increments on the initial decision even when
the BSP takes its outgoing slot back. Preserve that event. In profile
builds the BSP also records the outgoing slot number in the stack-local
dispatch scope. After consuming Next, sample the installed trap slot
once under BSP_TRAP with interrupts masked and no scheduler guard.
The sample grants no authority and never dereferences an old object.
Count one destination even if selection needed multiple tickets.
There are no new remote dependencies or acquisition edges. The BSP
owns the totals until the usual program report and reset.

Compare slots only. An equal slot does not prove uninterrupted execution,
a stable incarnation, or absence of AP service between the two samples.
Different slots do not prove that an AP accepted the outgoing task.
Record observer mode and keep the profile read out of ordinary builds.

## Retain a migratable BSP worker with no shared contender

A dynamic BSP slot on SMP used to need shared handoff on every timer
outside PAIR, even when there was no alternative placement. Repeated
same-slot selections motivated a narrower decision. Never use slot
equality to authorize it. Keep the existing claim, pin, trap role and
payer continuously. There is no publication, remote acknowledgement,
cancellation or release of the continuation on success.

Require an inactive PAIR, no dedicated sets, no published shared
placement in either band, no pending BSP reply or deferred write,
and a nonempty ordinary default-weight CPU path without guarantees
or caps. An idle AP must still be offered any queued AP work. A busy
AP can serve its own admitted queue independently. The final BSP
queue check catches a newly visible local offer. The same BSP is the
policy writer and cannot change policy in the masked timer trap.
An arrival after the checks competes at the next decision. Preserve
the original gates for fixed, uniprocessor and desktop tasks.

Charge the active clock and revalidate the period and limit as before.
A failed recheck falls back with the updated charge boundary. No new
lock, pin, wait or queue scan is needed. No caller may retain a clock
reference after the execution claim ends. The BSP alone counts these
retentions in profile builds and verifies zero attempts before resume.
The first trial required no idle AP and no AP queue at all. That
excluded useful renewals even when there was no other work to move.
Keep mixed-demand and weighted service gates. This does not authorize
bypassing an actual shared candidate or extending an expired pair.

## Separate AP dispatch from remote stealing

Previously the same Boolean decided whether an idle CPU could find a
victim and whether a busy CPU had to abandon local selection. Thus a
single ordinary placement on one CPU could force all eligible APs to
seek RUNTIME on their next timer or after one peer yield. This tied
independent queues together even when a distinct successor was ready.

Classify placement once after publishing the outgoing task. An arrival
on this AP takes precedence over every victim and retains the one-yield
rule above. The first remote-only prototype skipped stealing whenever
another CPU had work. It failed the observed four-CPU sibling deadline
after 92382 peer yields and ten timer switches. The trace shows a stall,
without proving which individual task was delayed. Remote placement
alone cannot demonstrate service.

Split the existing own-queue dequeue counter by destination CPU.
A prototype tracking only the last visible owner discarded information
whenever other queues arrived. The four profiles passed but only 63
yield switches used this path, with no timer coverage. The new AR3
coverage check failed. Preserve independent history per owner.

While all serving CPUs are busy, permit a distinct eligible local winner
on timer or yield without relay credit or RUNTIME only if every eligible
victim has taken work since its last observation by this AP. Each
observer stores the low byte of each peer's cumulative count, initially
zero. An unchanged byte, including an exact multiple of 256 advances,
keeps shared-pressure policy. Record all samples even on rejection.
A previously unseen dequeue can justify one decision, even if it came
before the current placement. Count selection including staging, not
completion or guaranteed service of any individual tenant. No sample
confers access to a record. Retain own-arrival priority and resample
at the next decision. An idle indication
or lack of a different winner under pressure returns to settlement and
stealing. Idle scanning still sees every eligible victim. Excluding a
victim via CPU sets grants no permission to run its tasks.

The AP runs with IRQs masked. After root release, enqueue publishes
the outgoing record. Only the winner of the existing queue unlink
against steal or recall can change QUEUED to RUNNING. The outgoing
index is a comparison key only. Recheck recall, CPU policy, guarantees
and open budget before claiming execution and pinning the incoming root.
Failure publishes a return for settlement, including releasing any
claim on pin failure. Successful entry keeps the original authority
and payer. Neither decision stores a new reference or receipt. Quiesce,
recall and retire loans before reuse as before. The profile counts only
successful local starts and verifies the per-CPU runtime ticket baseline.

A final count change can justify at most one extra decision per
observing AP. Relaxed counters cannot bound propagation delay. There is no
independent progress guarantee for that owner's backlog. A peer with no
distinct local winner can still steal. Period close, own arrivals, idle
refill, calls and cancellation still reach shared state. This decision
does not cover the BSP, the primary loan bank or the D02 stall.

The host classifier covers 64 combinations. The queue test races recall
against both decisions. The bounded model enumerates publication among
two successive decisions and detects a broken remote-first classifier
at PD. The AR3 reader checks remote yield and tick coverage across the
four profiles and reconciles the disjoint switch counts.

## Publish a parked receiver to its active home AP

Trace before this change (408770f). A successful send to a parked
worker leaves TABLE-only transfer because it must edit task membership.
Under RUNTIME then TABLE, post unlinks one waiter. Tasks::answer moves
the frame out of saved, fills in status and value and immediately calls
set_runnable. That writes the same frame back into saved and links a
shared band. The AP's local selector cannot consume this frame. Some
scheduler transaction under RUNTIME must remove it and publish a loan
before the AP can execute it. This dependency exists even if the
receiver's previous AP has a local dispatcher already running.

Use the existing per-task AP loan as the sole destination when safe.
Under both guards, after validating the send and unlinking the waiter,
check a successful parked reply, a matching payer, an unclaimed and
unpinned root, placement permission, an ordinary default-weight path
without caps or guarantees, and an open period. Preserve BSP affinity
and restart restrictions. Do not bypass a pending guarantee, the
destination's shared queue or an idle refill. The original occupancy bound
was superseded by [committed admission](0177-execution-ownership.md).
Any failed check leaves the completed frame with the shared placement
path. Registration and parking now share a lifecycle transaction.
Close and deadlock recovery use their original paths.

No fresh idle CPU is selected. A positive local count under RUNTIME
means the owner has an existing loan. A queued offer has the original
wake protocol, a running owner rechecks its queue, and an owner with
a stopped loan must settle under RUNTIME before sleeping. Only RUNTIME
can clear the ledger count. The AP checks offers again after announcing
idle. This decision adds neither an IPI nor a wait for acknowledgment.

Commit only at local queue insertion after the record, home, authority,
payer and loan identity are initialized. No post-commit retry on a
shared band. The destination may claim before the sender releases TABLE.
It switches roots to refresh mappings and checks policy and recall
again before execution. Recall, steal or failed validation recover
the answered context via the existing loan protocol. Do not reinsert
the waiter or redeliver the message. Keep the charged task and space
alive until claim release, unpin and loan collection before slot reuse.
A stalled peer can still block recall of a running task (D02). A queued
task is removable by its existing queue guard.

This removes an intermediate shared placement for eligible messages.
Senders still enter RUNTIME for the wait graph. A direct AP handoff
verifies the local dispatch ticket baseline. AP loop starts may include
shared work. The profile distinguishes both and accounts for every
publication recovered before entry. Counters cover this destination
only. They cannot establish whole-system speedup or end-to-end
lock freedom.

## Distinguish remote timer opportunities from successful starts

At 685a14e the four profiles had 1,687 AP timer switches and no
remote timer starts. Those aggregates do not show where the paths
diverged. A local timer departure first needs a renewable ordinary
payer. The twelve sustained pressure workers all have non-default
weights. They must return for shared selection at expiry. Most ordinary
workers in that workload yield or block before their one-shot timer
expires. A successful remote yield therefore says little about timer
coverage.

Keep the original phases and all placement, weight and service rules.
After measuring weighted pressure, activate eight independent ordinary
spinners alongside the twelve weighted tenants. Use existing receive
rights and the normal start acknowledgement. For a fixed one-second
guest interval keep the supervisor runnable. Require positive CPU
deltas for all twenty domains and retain cancellation, reaping and
resource reconciliation. No kernel counters or placement hints are
visible to workers. This creates opportunities without guaranteeing
an interleaving. Continue rejecting a matrix with zero remote timer
starts.

Only in lock-profile, each AP counts its timer decisions after requeue
with IRQs masked. Six relaxed counters per CPU share the program
lifetime and reset boundary of the existing handoff counters. No new
queue, guard, authority, pin or wait. The first three classify the
original snapshot. Subsequent counts use the actual owner observation,
idle decision and successful unlink. Count successful starts at the
existing post-pin boundary. A failed claim leaves the normal fallback
and rollback rules unchanged. Selection alone cannot satisfy coverage.
