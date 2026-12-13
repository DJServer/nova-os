# Milestone 134 — Tenant teardown and recovery

Local implementation in `f53f3b2` on top of `2154bb7`. See [ADR 0134](../adr/0134-tenant-cleanup.md) and [audit P0-03 and P1-05](../audits/2026-12-12-tenant-isolation.md).

## Regression

Adding the reopened owner check to the previous manager test reproduced P0-03. QEMU halted with status 59 but owner 1001 still had guarantee 8, limit 32, no records and no data. The old recursive removal also stopped after eight levels.

## Evidence

The focused QEMU run used the domains image with 128 MiB, an 8 MiB v2 data volume and the workload package. The host checked the volume tree, the aggregate reservation and each test owner's quota after reopening. Available space below excludes the volume reserve and the sum of owner reservations.

| Primary volume | Reserved blocks | Available blocks |
| --- | ---: | ---: |
| web and db | 78 | 1881 |
| web after db removal | 43 | 1921 |
| web and cache after churn | 78 | 1881 |

The 40-block gain includes 35 reserved blocks and five previously allocated blocks. All five quota fields of 1001 were zero after removal. The test then reinstated the historical 8:32 quota, refused reconciliation of live owner 1000 and reconciled empty owner 1001 twice. Cache received the released guarantee under owner 1002. Three additional create/destroy cycles left no quota or reservation for their owners.

The interrupted cleanup copy contained a system-owned file at the end of 55 nested directories. Cleanup stopped at that file. Two forced guest stops preserved the exact cleanup identity and the file contents. The host moved the file outside the tenant tree, preserving its data. The next boot completed 56 removals and retired the marker. Web reached its fourth start with its persisted counter. The other recovery copy retained the interrupted publication tests from Milestone 133.

Selected serial lines from the focused run

```text
Cleanup pending: db owner 1001.
Refused: cleanup pending, check owner and volume before retry.
Tenant db destroyed: 0 tasks cancelled, 56 records removed.
Tenant db destroyed: 1 tasks cancelled, 3 records removed.
Owner 1001: no records or reservation remain.
```

Host tests in both arithmetic profiles cover empty directories, busy handles, foreign records, unrelated records of the same owner, the maximum path length, a three-chunk file, reopening after each cleanup operation and torn writes at every block of the final transaction. Each reopened state retains either the root with its complete limits or neither.

## Limits

The manager serializes removals and requires operator review of historical owner IDs. A conflict leaves the intent pending and prevents configuration changes until recovery. It does not infer ownership from an unused number. The bound is one chunk or inode per step and traversal up to the legal path length. There is no measured storage latency guarantee. QEMU and the in-memory store do not establish physical drive power-loss behavior.

## Validation

On 14 December 2026, cargo xtask check and cargo xtask test returned zero. The full run passed 377 host tests and reported 116 QEMU exit statuses. The focused cargo xtask test-manager rerun included the final two additional post-boot capacity assertions. Five normal boots exited 59 and three intentional SIGKILL interruptions exercised recovery. Both cleanup tests passed separately in debug and release profiles.
