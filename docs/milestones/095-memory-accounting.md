# Milestone 095 — Memory accounting acceptance

Built on `main` at `122cc4b54a48295a25c373022d548b8a839d98cb`. [ADR 0095](../adr/0095-memory-accounting.md) charges memory to the resource domains of [ADR 0094](../adr/0094-resource-domains.md) within the model of [ADR 0093](../adr/0093-tenant-resource-model.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Every frame of an address space is charged to the task's domain. | The root held the supervisor's 10 frames, all in the system domain and none in the root itself. Tenant A held its task's 10 frames, all in subdomain A1, and tenant B's task found every frame of its domain charged to that domain. |
| A heap's frames follow it. | Tenant C's task grew its heap by 3 pages, and C's charge rose from 10 to 13 frames. Its reclaim returned 13 frames. |
| A shared buffer is charged to its creator's domain. | A 2-page buffer raised the root from 10 to 12 frames, and its destruction returned 2 frames. |
| Teardown returns every charged frame. | Destroying tenant A reported `frames=10`, tenant C `frames=13` and tenant B, after its task exited, `frames=0`. The kernel asserted that each removed domain held nothing. |
| The counters match the frames held. | Every memory query recomputed the subtree's frames from the address spaces and the buffer table and matched the ledger. At program end every domain held nothing, and the root held 10 frames at the start and the end. |
| Preserve earlier behavior. | Every other console, desktop, storage, network and SMP scenario passes with the charges and retirement assertion active. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree, capability and ledger tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 175 host tests and 83 QEMU scenarios passed, the domains guest among them. |
| Mutations | Charging no heap frames, charging no buffer frames, not moving a task's charge when it joins a domain, and spawning a child with no charge each stopped the kernel at the ledger cross-check, and the guest never returned to the prompt. A host test covers uncharging more than was charged. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Nothing is bounded yet, and kernel per-task state in fixed tables is not charged. The ledger lives as long as one boot-console program, and only the domain supervisor can read it.
