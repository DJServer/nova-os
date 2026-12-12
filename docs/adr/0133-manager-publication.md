# ADR 0133 — Publishing a tenant policy

Accepted for Milestone 133. This replaces the save protocol in ADR 0131 and the intermediate compensation scheme in 973bd53.

## Context

A refused CPU change used to leave an earlier frame update visible. Separate compensation calls still let a workload run with temporary settings. After a crash the manager also risked deleting the only complete configuration. A workload launched before its policy was durable could create data under an owner that the next boot would reuse.

## Decision

The manager remains the single configuration writer. It builds a candidate table, writes the complete text to tenants.tmp and closes the handle. Positive short writes advance the cursor. Zero progress, oversized counts and write errors stop the command. The previous configuration stays authoritative throughout staging. The kernel trusts the manager to serialize the same policy it submits. The kernel enforces admission, ownership and publication.

A manager-only [task operation](../specifications/ABI.md#manager-publication) holds the runtime lock through admission and a single v2 transaction. It supports the root and direct tenants. A direct tenant's changes affect only its own and the root's domain records. The kernel saves these records, checks the requested policy using the ordinary admission rules and restores both on failure. Scheduler settings change only after storage succeeds. The manager installs its in-memory candidate and acknowledges the command only after the call succeeds.

The v2 transaction rotates tenants.conf to tenants.new if present, renames tenants.tmp to tenants.conf and applies block and record limits together. For creation it also moves the new tenant directory from manager/pending to tenants/NAME. The inode identity stays unchanged. The v2 superblock commit is the publication point. This reuses the existing format, checksums, allocation reserves and failure model.

A new workload is loaded and charged as a pending child. It cannot run or create records before publication. The manager leader must own that child and hold configure authority over its domain. The pending directory must match the domain namespace and owner. Failure destroys the domain, collects the child and removes the empty directory. Success queues the child under the same lock. Startup removes an abandoned empty pending directory before provisioning. A nonempty directory stops recovery for inspection. The manager reserves this path exclusively.

## Recovery

| State on disk | Startup action |
| --- | --- |
| Neither configuration exists | Start with an empty table |
| Only tenants.new exists, including legacy interrupted saves | Read and promote it before accepting another change |
| tenants.conf exists, with or without a backup | Select tenants.conf |
| Partial or complete tenants.tmp | Ignore it and remove it before the next save |
| Unpublished manager/pending | Remove the empty directory, retaining the last committed owner counter |

Promotion is a single rename. A retry finds either the replacement or the canonical file. The previous backup can be retired during staging because the current configuration remains canonical. Aborted transactions cannot publish a new reservation independently of the configuration. A crash after commit but before acknowledgement selects the committed generation.

## Costs and limits

A manager commit holds the runtime lock during synchronous storage work. No latency bound is claimed. This private interface couples the kernel to three manager filenames and a pending directory. It avoids a general transaction capability and excludes nested managers. The v2 writer assumes its existing ordered block store and a trusted system volume. Tests cover injected write failures and torn blocks, with no claim about volatile physical drive caches. The manager has eight slots. Reclaiming an already committed tenant's records and reservations through interrupted destroy belongs to Milestone 134.
