# 0146 — Allow independent CPU charges during an open period

Replace the exclusive ledger lock in ADR 0142 with one aligned active
flag per CPU and one closing flag. Interrupts stay masked. A charge
publishes its CPU flag, checks closing again, and adds atomic deltas up
the entire ancestor path before clearing the flag. Only the runtime lock
holder may close a period. It blocks admission and drains the flags before
sampling and resetting counters. No charge waits on the runtime lock.

All flag operations are sequentially consistent. If a closer missed a
new announcement, the second closing check must observe closure or run
after reopening. A charge which passed the check first must finish before
the closer passes its flag. The guard clears on normal return and host
unwind. Concurrent readers of limits remain advisory. Root additions
still contend and a descheduled vCPU can delay close. The gate introduces
a scan of 256 flags per rollover. No speedup is assumed.

Rollover visits fixed and occupied task records in slot order. Unthrottle
uses an occupancy snapshot because it mutates placement. Queue and generic
spin locks poll read-only after failed acquisition before retrying their
original compare-exchange. The runtime ticket lock and lock order remain.
