# Milestone 079 — Exclusive task execution ownership acceptance

Built on `main` at `185e41df86c134b34993110d96effc684c271ccb`. [ADR 0079](../adr/0079-scheduler-ownership.md) defines claim, pin and retirement ordering.

## Criteria

| Criterion | Evidence |
| --- | --- |
| One CPU can claim a task at a time. | Two host threads contend for one root. Exactly one wins. A stale release from the previous owner fails after transfer. |
| Keep ownership while the scheduler enters the bootstrap root. | Host tests unpin and edit an owned task root. Other claims and retirement remain blocked throughout. BSP user traps validate the current slot, logical owner, active CR3 and physical pin. |
| Transfer ownership on different CPUs. | Four- and eight-vCPU guests verify BSP → AP → BSP. The AP's claim fails while the BSP owns the task on the bootstrap root. The BSP's claim fails while the AP owns and actually loads the task root. Both guests reclaim the six private frames after departure. |
| Preserve ordinary boot and task lifecycle behavior. | The one-vCPU, missing-RSDP and incomplete-shootdown guests skip the AP ownership probe and finish the task demo. The full suite exercises timer switching, IPC, heap changes, child collection, service restarts, and retirement. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the host mailbox, residency and ownership tests.
- `cargo xtask test-cpu-topology` runs the five focused QEMU cases. The successful transfer is recorded in `target/genesis/serial-console-probe.cpu-topology-{4,8}.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The focused guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. All seven host tests passed, including two new ownership tests. |
| `cargo xtask test-cpu-topology` | Exit 0. Each of the two SMP guests rejected both competing claims, completed the ownership transfer, and reclaimed six frames. All five guests completed the task demo and exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 120 host tests and 81 QEMU scenarios passed. The ordinary no-VGA guest retired all four tasks, returned replies 42 and 118, halted at CPL 0 with interrupts masked, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still runs user instructions and owns the service and run queues. The AP validates the handoff and CR3 transition in ring zero. Dispatching user code on APs, cross-CPU ready queues, and hardware validation remain open.
