# Milestone 073 — ACPI CPU topology acceptance

Built on `main` at `0ad368a953a9e8c01a0f2c562021c05645700627`. [ADR 0073](../adr/0073-acpi-cpu-topology.md) describes the firmware mapping and ownership contract.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Discover and identify the bootstrap processor on one- and four-vCPU guests. | The boot trace and `cpus` command agree on the LAPIC address, the APIC and ACPI IDs, and the processor count. Each guest completes the existing four-task demo and returns to the console. |
| Recover safely from unusable firmware inputs. | Host fixtures cover RSDP and table checksums, oversized and malformed tables, unreadable physical pointers, ambiguous records, and a missing BSP. A test image omits the RSDP request and runs the four-task demo through the existing bootstrap path. |
| Handle both legacy and extended processor records. | Host fixtures exercise the RSDT and XSDT, sparse and 32-bit APIC IDs, a 64-bit LAPIC address override, and the exclusion of disabled and online-capable-only IDs. |
| Preserve the build and boot gates. | `cargo xtask check`, `cargo xtask test`, and `cargo xtask image`. |

## Reproduce

- `cargo test --locked -p nova-tests --test acpi` runs the firmware table fixtures.
- `cargo xtask test-cpu-topology` checks the three QEMU configurations. Logs use the `target/genesis/serial-console-probe.cpu-topology-*.serial` pattern and `target/genesis/serial-console-no-rsdp-probe.cpu-topology.serial` for the missing handoff.
- Use `cpus` from the boot console to see the snapshot of enabled processors reported at startup.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The dedicated guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and the freestanding kernel and user checks passed. |
| `cargo test --locked -p nova-tests --test acpi` | Exit 0, all seven fixture tests passed. |
| `cargo xtask test-cpu-topology` | Exit 0. The one- and four-vCPU guests reported BSP APIC 0, the configured count and LAPIC address `0xfee00000`. The guest built without the RSDP request reported `CPU topology: unavailable.` at the console. All three completed the demo with replies 42 and 118 and exited 59 after `halt`. |
| `cargo xtask test` | Exit 0 with local network access. All 111 host tests and 79 QEMU scenarios passed. Ordinary no-VGA boot exited 0 after all four tasks retired and replies 42 and 118 were recorded. |
| `cargo xtask image` | Exit 0. Built the ordinary EFI image at `target/genesis/novaos.img`. |

## Scope

The inventory is a snapshot from x86-64 ACPI firmware. CPU hotplug, AP startup, interrupt routing and per-CPU scheduler state are follow-up work.

The missing-handoff test keeps ACPI enabled in OVMF and omits the RSDP request in the kernel image. Booting with `-machine acpi=off` produced no kernel serial output on this OVMF build.
