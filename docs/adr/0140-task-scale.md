# 0140 — Count workers separately from bootstrap slots

Accepted. Four fixed task slots used to leave only 1,020 paged child slots.
Increase the virtual reservation to 1,280 task slots and as many capability
pages. Adding 256 pairs preserves the 512-page leaf boundary. Object memory
now spans nine leaves. Records still acquire charged frames on demand.
The tree can hold 1,276 children plus the supervisor. The ceiling remains
finite, so the longer-term dynamic table gate stays open.

Run cargo xtask test-task-scale on a 256 MiB single-CPU guest. A probe-only
supervisor reserves 16 tasks for each of 64 tenants and fills two 16-entry
mailbox grant lists per tenant. Each worker sends its ordinal before
competing for a wait slot. One can block per tenant and others yield on
contention. Require unique acknowledgements, rejection of every seventeenth
spawn at the tenant limit, simultaneous charges, cancellation and collection
of each identity, and restoration of all object counts and frame totals.
The host checks spawn and cancellation counts separately from guest totals.
The M139 local run reached 1,025 tasks and 2,048 grants, cancelled 1,024
children and returned to 11 frames. QEMU exited 59.
