# Milestone 074 — Additional processor startup acceptance

Built on `main` at `95c7065b5045333c64b6421aa67b5ad8bc793afd`. [ADR 0074](../adr/0074-ap-startup.md) describes startup ordering and CPU ownership.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Release only a complete handoff matching the ACPI inventory. | A host test accepts reordered descriptors and rejects a different bootstrap ID, a missing processor, a duplicate or a mismatched UID. A four-vCPU guest without an RSDP handoff skips AP release and runs the task demo. |
| Move each released AP to a separate guarded kernel and emergency stack. | In four- and eight-vCPU guests, each AP reports the bootstrap kernel root and a distinct stack and IST page. Each AP confirms that both guard pages fault on its own IST before it reports parked. |
| Retain the existing BSP runtime. | One-, four-, and eight-vCPU guests run the same task demo and return to the boot console. Each guest halts with QEMU exit 59 on command. |
| Preserve the build and boot gates. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test acpi` verifies ACPI parsing and the loader inventory match.
- `cargo xtask test-cpu-topology` runs the one-, four-, and eight-vCPU cases and the four-vCPU missing-RSDP case. Logs follow `target/genesis/serial-console-probe.cpu-topology-*.serial` and `target/genesis/serial-console-no-rsdp-probe.cpu-topology.serial`.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The startup guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test acpi` | Exit 0. All eight tests passed, including the loader inventory match. |
| `cargo xtask test-cpu-topology` | Exit 0. Serial recorded `0/0`, `3/3` and `7/7` APs parked. Every released AP reported its own stack and both successful IST guard probes. The fourth guest skipped AP release with the RSDP response absent. Each guest completed the task demo with replies 42 and 118 and exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 with local network access. All 112 host tests and 80 QEMU scenarios passed. Ordinary no-VGA boot exited 0 after all four tasks retired and replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

The BSP runs all tasks and owns device access. APs enter the kernel and then park with interrupts masked. Exercised hardware is QEMU Q35 with EDK II and the pinned Limine loader. AP timers, interprocessor wakeups, per-CPU scheduling, and validation on a reference PC remain open.
