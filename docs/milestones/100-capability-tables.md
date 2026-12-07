# Milestone 100 — Capability tables acceptance

Built on `main` at `01ebf59`. [ADR 0100](../adr/0100-capability-tables.md) is the second part of roadmap item 6, kernel object scale. It moves each supervised task's capability table into kernel object memory, following [ADR 0099](../adr/0099-kernel-object-memory.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Capability tables come from frames charged to their domain. | Each supervised task's table is a kernel object page, and the task's domain is charged one frame for it. The root held 11 frames at the start, the supervisor's 10 and its table. Tenant A held 12 and tenant C 14. The usage cross-check counts one table frame per supervised task. |
| A task holds more than four capabilities. | Tenant B created five subdomains in capability slots 1 to 5. In the scale phase the supervisor held 38 capabilities, the last in slot 37, while one tenant held 37 domains in 36 record frames and the tree held all 48 frames. A host test fills all 256 slots and reaches slot 255. |
| Admission covers the table. | A spawn admits the task slot, then the address space's frames and the table's frame, before the table is allocated. The guarantee and limit phases pass with the new numbers: a guarantee of 16 was refused with 15 frames left, and the adversary grew 4 heap pages before memory ran out. |
| Retirement returns the table. | Each table returns scrubbed after its task's address space. Both runs in one boot ended with the root back at 11 frames, and the program-end check found every frame returned. |
| Preserve earlier behavior. | The Milestone 094 to 099 phases of `run domains` pass with the table frames counted. Every other console, desktop, storage, network and SMP scenario passes, and programs other than the supervisor take no table. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree, capability, quota and resource tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. The first run stopped in the smoke check, which expects a retired task's own frames first in the recycled pool. Tables now return after the address space. |
| `cargo xtask test` | Exit 0. All 190 host tests and every QEMU scenario passed. |
| Mutations | Four mutations were caught. Without the table's frame charge, the kernel stopped at its usage cross-check. With tables never unmapped, the next spawn into the same slot stopped at the assertion that an object page is unmapped. With four slots, tenant B's fifth subdomain was refused, and the host test of a full table failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Table pages are fixed per task slot, because tasks are still a fixed table of four. Tables have one page each. Buffers, grants, mailboxes and tasks remain fixed tables, and the 64-tenant scenario waits for tasks.
