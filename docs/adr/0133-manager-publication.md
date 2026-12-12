# ADR 0133 — Publishing manager configuration

Accepted for the first part of Milestone 133. This updates the save protocol in ADR 0131.

## Context

The manager used to configure frames before CPU admission and overwrite its only recovery file on the next save. A later refusal could leave a live quota different from the one listed. Repeated interruption could lose both generations.

## Decision

The manager is the sole writer. At startup prefer tenants.conf. If only tenants.new exists, read it and promote it to tenants.conf before accepting commands. Ignore tenants.tmp even if it appears complete.

Build a candidate table and serialize it into tenants.tmp before changing live policy. Retry positive short writes and reject zero progress. Remove stale backups only when the current generation is already canonical. Rotate tenants.conf to tenants.new and rename tenants.tmp to tenants.conf. The second rename commits the configuration. Only then replace the in-memory table and acknowledge the command.

| Interrupted operation | Selected on restart |
| --- | --- |
| First save before publication | Empty initial configuration |
| Staging or retiring an old backup | Current tenants.conf |
| Rotation completed, publication pending | Previous generation in tenants.new |
| Publication completed | New tenants.conf |

For a refused live update, restore the requested fields. Frames, CPU and weight come from kernel readback. Disk and I/O rely on the previous policy and initial zero defaults. Capacity compensation restores both units. If compensation fails, exit the manager so its workload tree stops. Zero is reserved for querying weight. Reject invalid weights on input and report ignored configuration lines on restore.

## Limits

This assumes individual VFS renames recover atomically. Separate kernel calls can expose intermediate settings to running tasks. Compensating writes may fail after usage changes. A crash after namespace binding or disk quota changes can leave persistent effects outside the selected configuration. An owner intent record and replay are still needed before claiming crash consistency across these operations. Destroy cleanup remains in Milestone 134.
