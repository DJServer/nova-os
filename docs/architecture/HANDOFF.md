# AR1 handoff review

Reviewed ab02b67 against [ownership](OWNERSHIP.md), [waits](LOCKING.md)
and [obligations](INVARIANTS.md). This is a source walkthrough and design
decision. Proposed epochs, deadlines and quarantine are implementation
requirements. No independent reviewer or runtime proof is implied.

## Walkthrough and decisions

| Path | Current commit and escape | Required change |
| --- | --- | --- |
| D01 local | tasks/rotation.rs switch swaps the trap continuation under PAIR after CR3 and pin transfer. Two turns, an expired period or pending shared work force fallback. Observer inspection does not withdraw. | Freeze the slot generation during the handoff. Retain contexts across unrelated mutations. Commit only after successful claim and pin. |
| D01 fallback | tasks.rs RuntimeSlot::synchronized restores both spaces and requeues one waiter. AP depart publishes RESIDENT or RETURNED after root departure. ready::depart handles local records separately. | Use one destination inbox per CPU. A full inbox leaves the source responsible. No synchronous global refill on a local hit. |
| D02 recall | call_guard passes the reserved ticket up the AP stack for settlement after departure. mailboxes::transfer retries with recall checks. ap/loans.rs recall polls until withdrawal or return. No independent bound for a stopped peer. | Acknowledge through a per-loan return cell without taking the requester's guards. Never abandon a reserved ticket. Stop issuing new tickets to a quarantined peer. Removing mandatory ticket progression is necessary for true failure independence. |
| D03 policy | cputime.rs reserve_slice records held time along the ancestor path. PeriodGate close excludes charges and waits for participants. slots.rs change_sets recalls before changing placement. | Bind lease to payer generation, ancestor path and period. Freeze new grants on policy change. Drain or carry residuals exactly once. Reject stale proposals and retain the previous policy on failure. |
| D04 idle | tasks.rs publishes idle during selection. Last queue check can avoid HLT. PIT and AP gates trigger recheck. Recovery polls at most 65,536 iterations with a time check. Remaining unconfirmed returns have no established cause. | Stamp sleep and publication with an epoch. Publish work before notification. Recheck epoch and queue before halt and after any return. A watchdog samples progress independently of the sleeping CPU. |
| D05 error and teardown | with_bootstrap restores the root even on an error result. ap/loans.rs depart flushes before unpin and release. domains.rs destroy snapshots victims before cancellation and frees records last. No safe remote release by timeout. | Mark dying before closing admission. Keep payer, frame and generation alive through last execution, translation, I/O and waiter acknowledgement. Unwind unpublished allocations in reverse order. |

## Protocol for M177–182

1. Identify an offer by slot, non-wrapping incarnation and transfer sequence.
   Include source, destination, policy epoch and lease identity. Retire a
   slot on counter exhaustion. A numeric index alone is never a receipt.
2. Withdraw the source continuation from eligibility under its owner.
   Save it before release publication. Flush the old root and drop its
   residency and execution claim before making the offer consumable.
3. Destination acceptance and source cancellation compete for one change
   from offered to claimed or withdrawn. Acquire the publication before
   reading the payload. Validate identity, placement and remaining budget.
   Failure before acceptance restores the source once. Failure after it
   returns a tagged refusal through the same completion channel. Never
   republish on an ambiguous result. Only the winner can pin and execute.
4. Late acknowledgements cannot modify a replacement. Keep a tombstone
   through all references. Account elapsed use before closing the lease.
   On recall, publish departure before attempting any shared settlement.
5. Bound local work to one offer and one reply attempt per dispatch.
   On busy retry via the owner queue. After two nominal AP quanta without
   acknowledgement, flag the transfer for a separate supervisor check.
   This is a detection target, not a demonstrated response bound. The
   supervisor must run without the stalled peer's lock. Isolate the peer,
   refuse further placement, retain charges and report degraded capacity.
   A missing watchdog or stalled global ticket blocks acceptance. Neither
   polling nor time passing proves safe reclamation.

Reject a central handoff worker because its queue would couple independent
tenants. Reject unconditional retry because receipt loss could duplicate a
claim. During migration retain the legacy shared path only before ownership
leaves the source. After commit use explicit return. Gate removal on I1–I8,
including cancellation on both sides of each commit and progress by a
third runnable task. Current stalls, period closure and unmatched wakes
remain open in the [register](../audit/TECHNICAL-DEBT.md).
