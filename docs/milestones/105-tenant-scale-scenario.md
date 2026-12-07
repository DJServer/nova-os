# Milestone 105 — Tenant scale scenario acceptance

Built on `main` at `2b7b6c3`. [ADR 0105](../adr/0105-tenant-scale-scenario.md) adds `run tenants`, the domain supervisor's scale scenario, and with it the QEMU check of roadmap item 6: 64 tenants with running tasks are created, charged and destroyed, and an adversary cannot take their guaranteed entries.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The scenario runs on a tree that holds the machine's memory. | `Tenants: the tree holds 29001 frames, 1021 tasks and 512 mailboxes.` on the 128 MiB guest, while `run domains` keeps its 48-frame tree and passes unchanged. |
| 64 tenants run tasks at once. | 64 domains (ids 2 to 65) each run an echo task (task ids 2 to 65, slots 5 to 68) with a request and a reply mailbox. `Tenants: every tenant answered its request.` follows 128 mailbox receives, each tenant answering `1000 + i` with its successor. |
| Every tenant is charged exactly what it holds. | `Tenants: each tenant holds 14 frames, 1 task, 2 mailboxes and 2 grants; the root holds 971 frames.` The supervisor checks every tenant, and the harness checks that the root holds its 11 frames plus 15 for each tenant. The kernel asserts the counters against the objects held at every query. |
| Guaranteed entries survive a contested table. | The adversary creates `320` mailboxes, the 512 of the table minus the 64 tenants' three guaranteed each, and is refused with busy (3), as is the supervisor's next attempt for it. Every tenant then creates its guaranteed third mailbox. |
| Teardown returns everything. | `Tenants: teardown cancelled 65 tasks and returned 960 frames; the root holds 11 again.` The harness counts 65 cancellations, 65 domain destroys and 512 mailbox creates and destroys. No task, domain, mailbox or grant stays charged. |
| The scenario repeats. | The harness runs `run tenants` twice in one boot with the same results. |
| Preserve earlier behavior. | Every console, desktop, domain, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-tenants` runs the scenario twice in one boot. The serial log is in `target/genesis/serial-console-domains-probe.tenants.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM unless stated.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 194 host tests and every QEMU scenario passed, the scale guest included. |
| `cargo xtask test-tenants` | Exit 0, QEMU exit status 59 after two runs. The whole command, image build included, took 20.1 s of wall time. |
| Mutations | Three mutations were caught by `cargo xtask test-tenants`. With the 48-frame cap applied to the scale scenario, the supervisor failed to guarantee its first tenant frames. With mailbox entries charged without admission, the adversary took the guaranteed entries and the kernel's invariant panicked with `domain charges overran the guarantees`. Without the startup argument vector, the kernel stopped at launch, because the scale scenario cannot start without it. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The per-task ELF and heap constants remain and are the last part of roadmap item 6. The scale gate's reference-server run waits for the reference hardware.
