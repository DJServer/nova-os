# Milestone 075 — Local APIC interrupts acceptance

Built on `main` at `a330574320777d7d7ce718355ac4883c28fab976`. [ADR 0075](../adr/0075-apic-interrupts.md) records interrupt delivery and CPU ownership.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Safely map the local APIC. | Host tests accept aligned reserved or unlisted addresses and reject addresses that are unaligned, out of range, or overlap another memory-map allocation. |
| Wake each AP with a directed interrupt and receive its one-shot timer interrupt. | Four- and eight-vCPU guests require exactly two wake acknowledgements and two timer acknowledgements from every AP. The test checks the total and every per-AP count. |
| Preserve single-CPU and missing-ACPI boot. | The one-vCPU and four-vCPU missing-RSDP guests produce no wake or timer observations. All guests finish the same task demo and exit 59 after `halt`. |
| Preserve the build and boot gates. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test acpi` covers the aperture and firmware validation.
- `cargo xtask test-cpu-topology` checks the one-, four-, and eight-vCPU guest boots, including per-AP interrupt counts and the missing-RSDP fallback. Inspect `target/genesis/serial-console-probe.cpu-topology-*.serial` and `target/genesis/serial-console-no-rsdp-probe.cpu-topology.serial`.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The dedicated guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test acpi` | Exit 0. All nine tests passed. |
| `cargo xtask test-cpu-topology` | Exit 0. All 3 APs and all 7 APs completed two rounds in their respective guests. Per-AP serial counters were `wake-ipis=2 one-shot-ticks=2`. All four guests completed the task demo and exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 with local network access. All 113 host tests and 80 QEMU scenarios passed. The ordinary no-VGA guest retired all four tasks, reported replies 42 and 118, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still runs all tasks and owns legacy PIT scheduling. APs handle wake and timer interrupts in their idle loops. The timer check measures event counts. Calibrated timing and validation on physical PCs remain open.
