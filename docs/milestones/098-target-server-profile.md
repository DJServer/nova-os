# Milestone 098 — Target server profile acceptance

Built on `main` at `a4c0f0c`. [ADR 0098](../adr/0098-target-server-profile.md) records the server class NovaOS is designed for. This milestone changes documentation only.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The current bounds are stated. | ADR 0098 lists each bound as of Milestone 097 with the constant or format it comes from: CPUs, tasks, domains, buffers, task memory, physical memory and disk. |
| The target is fixed. | ADR 0098 sets a design ceiling of 2 sockets, 256 logical CPUs, 4 TiB, 16 block devices, 64 TiB volumes, 1024 domains and 65536 tasks. It sets a 0.2.0 release target of 16 to 64 CPUs, 64 to 256 GiB, 1 to 2 NVMe devices and 64 tenants on the reference server, and 1, 4 and 16 vCPUs on QEMU. |
| Later milestones have rules to follow. | ADR 0098 requires run-time kernel tables charged to domains, identifiers without fixed-width masks, hot paths that do not grow with the machine, per-CPU state, NUMA-aware placement, disk formats sized for the ceiling and a test for every scale claim. |
| The roadmap follows the target. | The [Tenant Isolation Preview roadmap](../ROADMAP-TENANT-ISOLATION.md) adds kernel object scale as item 6 and a scalable volume format as item 11. It widens SMP to x2APIC, 256 CPUs and NUMA topology, and places the reference server inside the release target. The 0.2.0 criteria gain a scale gate and test CPU guarantees on 1, 4 and 16 vCPUs. |

## Reproduce

Read the documents above. `cargo xtask check` gates the commit, as for any change.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1. `cargo xtask check` exited 0. No code changed, so the QEMU suite was not rerun for this milestone.

## Scope

No code changes. The design ceiling is larger than what can be tested today, and claims above the release target remain design claims until they are measured on hardware.
