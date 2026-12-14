# 0142 — Serialize period close with an entire ancestry charge

M140. A task may be released outside the runtime lock. A sample followed
by separate counter clears could miss that charge or split it between a
child and its parent. A leaf spin lock now covers the ancestor walk and
rollover, including the probe snapshot. The caller has interrupts masked.
Order is runtime then ledger. No runtime entry, I/O or scheduling under
the ledger. Scheduling reads remain advisory atomic loads. This introduces
contention and needs measurement on the target machine.

Account the initial tasks to SYSTEM before direct dispatch. Previously
only ready queue insertion installed their period identity. At program
exit reconcile the sum of closed root periods and the open remainder with
retired cycles. On a one-CPU disk run the new invariant initially found
6,300,324,200 versus 6,312,678,616 cycles. The discrepancy disappeared
after binding bootstrap tasks at placement.

The probe samples both the victim and its only busy child over the same
window. Require matching rows, contiguous full periods, explicit uncovered
edges and exact duration reconciliation. Bound either edge and each full
period at 125 ms (nominal 100 ms plus 25 ms emulation slack). Check nominal
minima and elapsed-time CPU service over covered time. The five new fields
after completed bytes are prefix, covered, suffix and requested nanoseconds,
then total CPU microseconds. The supervisor is the only probe reader.
Weights require combined progress of at least half a CPU as well as the
share checks. These bounds do not certify host scheduling latency.
