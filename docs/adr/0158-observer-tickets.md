# 0158 — Attribute runtime lock waits to callers

Snapshot checks take the same ticket lock as task operations. A snapshot
count does not describe how many observer tickets waited. It also misses
acquisitions after runtime removal. Read the existing admission decision
once and return it alongside the guard to interested callers. Ordinary
lock and polling users retain their interface and ordering.

The single observer accumulates acquisitions and waits locally, including
attempts that see an empty runtime. It publishes both counters before its
transition to IDLE. The BSP reads the aggregate after joining that observer.
The host requires the two classes to reconcile with the aggregate, bounds
waits by acquisitions and checks that every snapshot had an acquisition.
Unsuccessful try_lock polls never take tickets and are excluded.

This is attribution by requester. Other CPUs may still wait behind an
observer or be affected by losing a CPU to diagnostics. A comparison
without an observer is required to estimate that effect. Counts alone
do not quantify waiting time or justify changing lock ordering.
