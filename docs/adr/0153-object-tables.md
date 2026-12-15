# 0153 — Size object ranges at boot and index live records in their own pages

ADR 0145 reserved identical virtual ranges on every machine. Keep the
old minimum for small guests. The BSP rounds usable memory up in 32 MiB
units, with four to twelve units. Each unit reserves 320 task slots and
capability tables, 256 domains and 128 buffers and mailboxes each. This
preserves the initial ratios. The ceiling leaves room in the single
512-entry mapping window for the three non-object entries and the
quadratic grant ranges. It is an implementation constraint, not a claim
that every machine has enough frames to fill every quota. The bootstrap
allocator supplies the page tables before admission starts. All CPUs
see one immutable layout and all roots share the kernel mappings.

Paged task records, created domains, buffers and mailboxes each have
an index with one anchor per 512 slots. An empty group has no bitmap.
The first live record supplies its last 64 bytes to store that group's
bitmap. A compile-time size check keeps the payload disjoint. The lock
holder initializes the bitmap only after successful allocation. When
removing its owner, transfer the bitmap to a remaining live record
before unmapping. Empty groups retain no pointers. Destructive scans
copy one group's bits at a time. New records still cost their owner
one scrubbed frame. No tenant can strand separately billed index frames
in another tenant's quota. Only the permanent and fixed records have
independent storage. No record may be read through an uninitialized
index or after removal.

The domain store supplies its own capacity to search, creation, set
checks and I/O accounting. Tasks, domains and IPC use the boot layout
for root quotas. Existing task ID, capability generation, handle and
grant semantics stay intact. The 256 capability slots per task, the
64-page shared window, the boot window ceiling, the grant directory
and fixed scheduler metadata remain separate constraints. This is not
unbounded allocation or live resizing of the boot address space.

Mailbox lookups try the offset between the most recently issued handle
and its record index. A hit requires both occupancy and an exact handle
match. Slot reuse may change the offset. Older live records remain
discoverable by the ordinary occupied-slot scan. No handle encodes
authority and the lookup never bypasses the caller's rights check.
