# 0145 — Grow grants by task-slot range

The first 16 grants stay in the existing object record. For additional
grantees, each mailbox or shared buffer owns a disjoint virtual range
with one leaf per 64 task slots. A live grant can be in either location,
never both. Always check both before insertion. Retirement precedes task
slot reuse. A grant retains its original domain even if placement changes.

The runtime lock serializes lookup, insertion, removal and teardown.
Both BSP and AP mailbox grant paths switch to the bootstrap root for
the frame window. The object domain pays for a new frame, the grantee
domain pays for the grant. The creator already controls grants. No send
or receive can trigger allocation. If admission or allocation fails,
undo a provisional buffer mapping. Remove and scrub an empty leaf before
returning its frame charge. Account live leaves during subtree audits.

For 512 objects of each kind the extra reservation is 20,480 virtual
pages, with 40 additional bootstrap leaf tables (160 KiB). Object data
frames remain demand allocated. Sparse scans enumerate set bits in word
order. The 1,280 task slots, 1,024 domains, 512 records per IPC kind and
fixed queue indices still constrain scale. This does not close the scale
gate. The grant ceiling in resource arithmetic is an upper bound, not a
promise of enough frames or address space for every possible mapping.
