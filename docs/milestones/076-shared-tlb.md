# Milestone 076 — Shared page TLB shootdown acceptance

Built on `main` at `e7c2c6e2f10a73f5eb2073b3db096145e96b80dc`. [ADR 0076](../adr/0076-shared-tlb.md) defines shared mapping and frame ownership.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Acknowledge the matching invalidation. | Host tests reject a replacement of an outstanding request and a stale or duplicate completion. |
| Propagate a remap and retirement to every participating AP. | Four- and eight-vCPU guests read distinct markers through the same virtual address before and after remap. Each AP acknowledges the remap and final unmap. The BSP reports both frames returned to the allocator. |
| Preserve frame ownership on incomplete shootdown. | The four-vCPU timeout image omits the first AP's final invalidation interrupt. The BSP waits within its polling budget, keeps both frames reserved, and continues the task demo. The harness rejects any recycle report in that guest. |
| Preserve the single-CPU, missing-ACPI, and ordinary build paths. | The one-vCPU and missing-RSDP guests run the demo without a shared probe. Build gates are `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the mailbox tests.
- `cargo xtask test-cpu-topology` runs the five startup cases. Multi-CPU traces are under `target/genesis/serial-console-probe.cpu-topology-*.serial`. The injected timeout trace is `target/genesis/serial-console-tlb-timeout-probe.cpu-topology.serial`.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The dedicated guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and the freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. Both mailbox tests passed. |
| `cargo xtask test-cpu-topology` | Exit 0. All 3 and all 7 APs observed both markers and acknowledged both invalidations. Each of those two guests returned two frames to the allocator. The timeout guest kept both frames reserved and completed the task demo. Each of the five guests exited 59 after `halt`. |
| `cargo xtask test` | The first run exited 1 after 72 QEMU cases because the one-vCPU legacy repository dependency guest reported its UTC clock unavailable. The retry exited 0 with local network access. All 115 host tests and 81 QEMU scenarios passed. The ordinary no-VGA guest returned replies 42 and 118 and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still schedules all tasks. The APs stay on the bootstrap root and handle kernel IPIs only. This stage covers a shared supervisor alias and its frame retirement in QEMU. Cross-CPU task address-space switching and physical hardware validation remain open.
