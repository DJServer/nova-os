# M176 — Validate BSP ownership at root publication

The BSP alone changes its current slot. It masks interrupts through
selection, execution claim, root switch and release. APs run through
separate loan records and cannot release a BSP execution claim.
Record the index, physical root, program and immutable role by value
after checking ownership and residency at the tracked switch. A switch
to the kernel root clears the record, including temporary service
restarts. A same-root resume republishes it. Release asserts that the
outgoing slot is no longer published.

The BSP-only cell uses SpinLock for safe interior mutability. No AP
takes it. No operation while reading the cell may acquire RUNTIME.
Each trap still checks stack bounds and compares active CR3 with the
published root. Grants, quotas, child handles and mailbox rights remain
live lookups. A mutable role or another writer to the current slot
would require revisiting this invariant.

An empty pair of run queues lets a BSP yield return its existing
success and zero result immediately. A concurrent arrival waits at
most until the next scheduling opportunity. Selection with work still
uses the normal scheduler. Leaving the current task for idle switches
root and releases ownership within one transaction.

## Wake diagnostics

Two 4 CPU runs had one more completed HLT than counted AP and PIT
interrupts (137 vs 136 and 166 vs 165). The PIC and APIC spurious
stubs previously returned directly. Both now count actual dispatches
during BSP idle with no EOI. The coverage check includes these counts.
The useful AP wake ratio excludes both. Multiple interrupts can precede
CLI, so aggregate coverage cannot prove individual wake attribution.

## Idle queues on an AP

A permitted AP yield may complete inside the current slice when
no CPU has published ready or guaranteed work, no grant is outstanding,
the BSP is active, the loan is not wanted, and no ancestor imposes a
cap. Charge elapsed execution, recheck the queues and recall, and
resume without rearming the timer. This is a served call but does not
end a slice. Subtract it separately in the lock profile. Require at
least one such return across the five mixed wake guests. A racing
enqueue still has the original timer as a scheduling opportunity.

Local timer renewals and in-slice yields both check elapsed period
time. An observed expired period goes to settlement for rollover.
This advisory test cannot enforce a bound on interrupt delivery or
the time spent waiting for the runtime.
