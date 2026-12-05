# Milestone 077 — Task address-space residency acceptance

Built on `main` at `b4ad5eb70feab31426fd6891cce6a13c77248e3d`. [ADR 0077](../adr/0077-address-space-residency.md) defines the switching and retirement rules.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Reserve a task root before loading it and retain the pin until leaving it. | Scheduler, context resume and system-call return paths share tracked CR3 switching. Host tests exercise all 64 slots and simultaneous pins from two threads. |
| Exclude live users from page-table edits and retirement. | Host tests check that a live pin blocks edits and retirement, that an edit blocks new pins, and that retirement permanently closes a root. |
| Exercise retirement on an AP. | In the four- and eight-vCPU guests, the BSP observes the AP's actual task CR3 and residency bit. Retirement fails while the AP holds the root. After the AP restores its bootstrap CR3, the BSP retires the root and recovers six frames. |
| Preserve normal boot and task lifecycle behavior. | The one-vCPU, missing-RSDP and incomplete-shootdown guests skip the residency probe and run the task demo. The full suite exercises preemption, blocking IPC, heap operations, restarts and frame scrubbing. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the host mailbox and residency tests.
- `cargo xtask test-cpu-topology` runs the five boot cases. See `target/genesis/serial-console-probe.cpu-topology-*.serial` for the topology runs and `target/genesis/serial-console-tlb-timeout-probe.cpu-topology.serial` for the injected shootdown timeout.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The dedicated guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. All five mailbox and residency tests passed. |
| `cargo xtask test-cpu-topology` | Exit 0. The four- and eight-vCPU guests each blocked retirement once and reclaimed six frames after the AP left. Each of the five guests completed the task demo and exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 with local network access. All 118 host tests and 81 QEMU scenarios passed. The ordinary no-VGA guest retired all four tasks, returned replies 42 and 118, halted at CPL 0 with interrupts masked, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

User tasks still run on the BSP. The AP probe exercises CR3 changes and retirement in QEMU. The injected timeout covers the preceding shared shootdown. For the residency exchange, the timeout path retains the disposable root and its frames by construction. Scheduling on APs, deferred retirement, shared task mappings, and physical hardware validation remain open.
