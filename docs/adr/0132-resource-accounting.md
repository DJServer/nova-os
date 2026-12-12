# ADR 0132 — Bound resource reservations before committing them

**Decision.** A configuration request may carry any unsigned 64-bit value. Treat arithmetic outside the representable budget as overcommit, including when release builds omit overflow traps. Replace a child's share only after subtracting its previous share and verifying the proposed total against the parent's guarantee. Bound hypothetical frame charges by remaining capacity before calculating spill. Keep zero-limit translation at the existing syscall boundary.

On volume v2, charge the unused guarantee plus tree space for each guaranteed owner. Validate candidate budgets against physical capacity, other owners and the removal reserve. Preserve copy-on-write scratch space during a quota update and check the resulting committed free space. Reject invalid stored quotas and impossible aggregate reservations as invalid metadata. Keep both existing record layouts and revision-zero read-only migration. Inspect individual records when accessed and reconcile totals in the existing full volume check. A scan on every VFS open would add a volume walk to every synchronous request.

**Failure model.** An authorized operator can submit extreme values. Older software could persist a wrapped reservation with a valid checksum. Never truncate such a guarantee to fit or silently select an older generation for a quota error. Preserve the source image for inspection and recovery from a known-good copy. Corruption in unrelated, unread records requires an explicit full check. Aggregate consistency alone cannot authenticate media.

**Alternatives.** Global overflow traps terminate the kernel on invalid input. Saturating addition can admit excess when the parent capacity is maximal. Explicit budget checks preserve the error contract and allow the caller to retry.

**Evidence required.** Run boundary and model tests under both profiles, check refused updates across reopen, and exercise the guest disk quota and I/O scenarios. The [audit](../audits/2026-12-12-tenant-isolation.md) records the original failures. Multi-setting transactions and tenant teardown have separate milestones.
