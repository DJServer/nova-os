# 0149 — Verify overlapping tenant transfers across a V2 restart

Two domains use the same virtual path in distinct namespaces. Both
write on boot one. On boot two the first checks its original content
and EOF while the other rewrites with a different pattern. Each worker
yields between calls. Compare the intervals from first completion to
last submission on the same guest clock. Reject disjoint intervals.
Validate both entire files on the host after each halt.

This is an interleaving and integrity test on one vCPU. It does not
measure simultaneous hardware operations, guarantee bandwidth, simulate
a power loss or replace the dedicated period tests. Per-call timing
excludes the explicit yield. The M141 isolated timings are historical
and should not be compared as a like-for-like performance baseline.
