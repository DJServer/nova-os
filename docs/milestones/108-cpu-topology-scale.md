# Milestone 108 — CPU topology scale acceptance

Built on `main` at `b93f60e`. [ADR 0108](../adr/0108-cpu-topology-scale.md) raises the CPU topology to the 256 logical CPUs of ADR 0098, reaches local APICs in x2APIC mode, maps AP stacks from frames and reports the NUMA topology from the SRAT and SLIT. It is the first step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The topology holds 256 logical CPUs. | `acpi::MAX_PROCESSORS` and `smp::MAX_CPUS` are 256. CPU sets are 256-bit `CpuMask` and `AtomicCpuMask` values, and `Residency` uses a 32-bit word. With 256 vCPUs: `CPU topology: BSP APIC 0, 256 enabled, LAPIC address 0xfee00000.`, 256 `CPU APIC` lines and `AP startup: 255/255 parked.` Host tests accept 256 x2APIC processors, refuse 257 and pin and take every one of 256 slots. |
| APIC IDs of 255 and above are reachable. | The Limine request asks for x2APIC. With `-cpu qemu64,x2apic=on`: `AP interrupts: x2APIC mode.`, `AP interrupts: 255/255 completed 2 rounds.` and `Shared TLB: 255 APs acknowledged both invalidations, 2 frames recycled.` APIC ID 255 is the xAPIC broadcast destination, so these IPIs need x2APIC. |
| xAPIC machines are unchanged. | The one-, four- and eight-vCPU topology guests report `AP interrupts: xAPIC mode.` and pass every earlier SMP probe. |
| AP stacks do not grow the kernel image. | With a static reservation for 255 APs, Limine stopped with `High memory allocator: Out of memory` in a 128 MiB guest. AP stacks are now frames mapped at `0xffff_fc80_0000_0000` for reported APs only, for example `AP 1: parked root=0x0 rsp=0xfffffc8000004fa0 guard-ist=0xfffffc8000007fd0/0xfffffc8000007fd0.` The guard probes still fault onto each AP's emergency stack. |
| The NUMA topology is discovered and reported. | `NUMA topology: 2 nodes, 3 memory ranges, SLIT distances.`, `NUMA node 0: proximity 0, 128 CPUs, 133824512 bytes, distances 10 21.` and `NUMA node 1: proximity 1, 128 CPUs, 134217728 bytes, distances 21 10.` in the boot log and in `cpus`. Node 0 lacks QEMU's legacy hole from 640 KiB to 1 MiB. Without an SRAT: `NUMA topology: not described (no SRAT).` Host tests cover sparse proximity domains, both processor entry forms, skipped entries, hot-pluggable memory, SLIT mapping, eleven malformed tables and two duplicated ones, all of which leave the processor inventory usable. |
| Idle CPUs are woken one per task. | The 256-vCPU boot reached the prompt in 23.5 s. Waking every idle AP on each push took 98.5 s, 72 s of it in the system-call probe. |

## Reproduce

- `cargo xtask test-cpu-scale` boots the 256-vCPU guest in two NUMA nodes, then a 16-vCPU x2APIC guest without an SRAT. The serial logs are `target/genesis/serial-console-probe.cpu-scale-256.serial` and `target/genesis/serial-console-probe.cpu-scale-16.serial`. `cargo xtask test` runs it after the topology scenario.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 203 host tests and every QEMU scenario passed. In this run the 256-vCPU guest reached the prompt in 22.2 s and the 16-vCPU guest in 3.1 s. |
| `cargo xtask test-cpu-scale` | Exit 0, QEMU exit status 59 for both guests. The 256-vCPU guest reached the prompt in 23.5 s and the 16-vCPU guest in 3.0 s. The command took 30.0 s of wall time, the build included. |
| Mutations | Five mutations were caught. With the x2APIC destination in the xAPIC position, the boot stalled after `AP interrupts: x2APIC mode.` and `cargo xtask test-cpu-scale` found no prompt. Waking every idle AP on each push, as before, missed the prompt within the harness deadline. With emergency stacks left unmapped, the boot stopped after the NUMA lines, before `AP startup`, and never reached the prompt. With every CPU slot in the first mask word, host tests `cpu_masks_hold_every_slot` and `every_cpu_slot_can_pin_and_prevent_retirement` failed. With SLIT rows taken by node instead of proximity domain, `slit_localities_are_proximity_domains` failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still schedules every ordinary task, and only the startup probes run user slices on APs. Per-CPU run queues, and system calls, IPC and revocation on the CPU that runs the task, remain for item 7. The NUMA topology is reported but not yet used for frame placement.
