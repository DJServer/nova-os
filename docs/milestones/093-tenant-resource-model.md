# Milestone 093 — Tenant resource model acceptance

Built on `main` at `dc526d9b0ca556b5f063c78f40838c54c478d2c5`. [ADR 0093](../adr/0093-tenant-resource-model.md) defines the model. This milestone changes documentation only.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The purpose is recorded. | [VISION.md](../VISION.md), the README, the architecture overview and the milestone record state that NovaOS is a server operating system for hosting tenants with controlled and isolated resources. |
| The current gap is stated. | ADR 0093 and the new roadmap list what the system lacks: a tenant object, resource accounting, CPU time measurement and per-tenant disk limits. The architecture overview says so above the description of the current system. |
| Guarantees and limits are both supported. | ADR 0093 gives each domain a guarantee, a limit and a weight per resource. Guarantees are carved out under admission control, limits may overcommit, and spare capacity is shared by weight. |
| Every resource has defined semantics. | ADR 0093 defines accounting, guarantees, limits and failure behavior for CPU time, memory including kernel objects, disk space, disk I/O and kernel object counts. It defers the network until after 0.2.0. |
| Isolation goals are explicit. | ADR 0093 states the threat model of mutually untrusting tenants, the required properties, the duty of shared services and the microarchitectural channels left open. |
| The roadmap follows the purpose. | The [Tenant Isolation Preview roadmap](../ROADMAP-TENANT-ISOLATION.md) orders the implementation from resource domains to the reference server and defines the 0.2.0 gates. The Desktop Preview roadmap is marked superseded and kept as the record of Milestones 067 to 092. |

## Reproduce

Read the documents above. `cargo xtask check` gates the commit, as for any change.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1. `cargo xtask check` exited 0. No code changed, so the QEMU suite was not rerun for this milestone.

## Scope

No code changes. The algorithms for CPU scheduling, memory reservation, the block I/O scheduler and the domain ABI are left to the ADRs of their milestones.
