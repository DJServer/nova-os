# 0164 — Renew uncontested guaranteed work at an AP timer boundary

The [M163 matched-load probe](../measurements/163-local.txt) showed that
four workers can mask underdelivery to a two-worker victim. Dispatch
through the common ticket lock after every 4 ms quantum can leave both
workers waiting. An 8 ms quantum also missed individual periods and
delayed the next timer check. Keep the original one-shot timer.

On an acknowledged timer interrupt only, a running loan can keep the
same CPU, address space and context. The AP checks for recall, competing
guaranteed queues and a per-loan renewal cap. It charges elapsed time
through the existing period gate before testing the remaining entitlement.
The running task and its ancestry stay live until the loan is returned.
A finite limit anywhere below root forbids renewal. At least one
non-root domain on the path must have a full nominal quantum left.
The AP rechecks recall and queued guaranteed work, rearms the timer and
returns to the same saved user frame. It does not acquire the runtime
lock or change any queue membership. No other interrupt, fault, yield,
exit or system call can take this path.

The AP owns the renewal count from dispatch to return. The bound is
24 renewals plus the first slice, one nominal 100 ms period at the
QEMU APIC rate. A new recall or a newly queued competitor after the
last check is seen at the next interrupt. CPU-set changes recall affected
loans before changing ownership. A program-wide diagnostic count is
reset between programs and read after all loans return. A renewal
continues the loan, so it does not increment loan starts or preemptions.

These are advisory reads of concurrent counters. They neither claim
future budget nor promise a wall-clock duration. A delayed virtual CPU
can miss a period boundary. New competing work may wait a quantum,
and ordinary work may wait while guaranteed service is outstanding.
The existing root and per-domain accounting remains authoritative.
