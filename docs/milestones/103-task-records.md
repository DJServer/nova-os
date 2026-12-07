# Milestone 103 — Task records acceptance

Built on `main` at `a989645`. [ADR 0103](../adr/0103-task-records.md) moves task state into task records and pages the domain supervisor's children into kernel object memory, which removes the two-child bound before the 64-tenant scenario of roadmap item 6.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A task slot's state is one record. | `slots::Task` holds the address space, the runnable context, the child state and the domain charges of a slot. The runtime's separate per-slot arrays for spaces, contexts, child states and charges are gone. Slots 0 to 3 keep their records inline, so every service, console, desktop, storage and network scenario keeps its slot numbers and passes unchanged. |
| The domain supervisor holds more than two children at once. | Its tree reports `Domains: the tree holds at most 1021 tasks and 1022 domains.` A crowd phase reports `Domains: the supervisor runs 3 children at once; each holds 12 frames with its record.` in slots 5 to 7, and the next spawn is refused with no memory (4) in the 48-frame tree. Teardown reports `Domain destroy: id=2 domains=1 tasks=3 frames=36`. |
| Each paged record is charged to the child's domain until it is collected. | Tenant A holds 13 frames: its task's 10, its subdomain's record, its task's capability table and its task's record. Tenant C holds 15. The harness checks both against the reclaim reports. The adversary of the memory phase grows 3 heap pages instead of 4, because its record takes a frame. Records of children whose domain was destroyed lose their charge with the domain and return their page when the supervisor waits for the child; the kernel's frame count at the end includes them. |
| Guaranteed task entries stay protected. | The object phase's pool is limited to 2 tasks with the victim guaranteed 1. The adversary's second task is refused with busy (3) while the victim's entry is free, and the victim then starts its task. |
| Buffer grants follow any task slot. | Grants are a list of 16 per buffer keyed by the grantee's slot. The domain guest grants a buffer to a paged child, and the charged grant is revoked when the child's domain is destroyed. |
| Fixed-slot facilities refuse paged tasks. | The IPC gate and the VFS gate deny a task in a paged slot before indexing their fixed tables. |
| Preserve earlier behavior. | Every console, desktop, domain, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-domains` runs the domain supervisor twice in one boot. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test objects` checks the object page layout.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM unless stated.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 194 host tests and every QEMU scenario passed. |
| `cargo xtask test-domains` | Exit 0, QEMU exit status 59 after two runs. |
| Mutations | Three mutations were caught by `cargo xtask test-domains`. Without the record frame charged, the kernel's check that domain charges match the frames held panicked. Without collected records released, the final frame count panicked at the supervisor's exit. Without the record charges of destroyed domains dropped, freeing the removed domain panicked with `a destroyed domain kept a charge`. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the domain supervisor's children use paged slots. Services, their mailboxes, the shell's file handles and init's channel grants stay keyed by the four fixed slots. Mailboxes move next, and the 64-tenant scenario waits for them.
