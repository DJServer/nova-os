# Milestone 094 — Resource domains acceptance

Built on `main` at `4a173da9154ef6488d663bf19d096fb4b5f25a19`. [ADR 0094](../adr/0094-resource-domains.md) defines the tree, membership, capabilities, operations and teardown within the model of [ADR 0093](../adr/0093-tenant-resource-model.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Domains form a tree under a permanent root and system domain. | The supervisor found 2 domains and itself under the root, created tenants with ids 2 and 3 under the root and subdomain 4 under tenant 2, and could not destroy the root. |
| Every task belongs to one domain. | The kernel reported `Domain spawn: task=2 domain=4` and `task=3 domain=3`. Queries counted one task in tenant A's subtree and one in tenant B. |
| Teardown cancels and reclaims. | Destroying tenant A printed `Task 2 reclaim: ... frames=10`, the scrub check and `Task cancel: id=2`, then removed 2 domains. The waiting supervisor collected the task as cancelled. Tenant C's task reused 10 recycled frames. |
| Capabilities are per task and go stale. | The A1 capability was refused as not found after the teardown. Tenant B's task could reach only its slot 0, and it held read, create and spawn but not destroy. |
| A tenant is confined to its domain. | Tenant B's task could not destroy its own domain or spawn. Every domain it created had parent 3, and it destroyed them again. |
| Each run starts fresh. | A second `run domains` in the same boot printed the same domain and task ids and completed. |
| Preserve earlier behavior. | Every other console, desktop, storage, network and SMP scenario passes, with children joining their spawner's domain. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree and capability tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 173 host tests and 83 QEMU scenarios passed, the domains guest among them. |
| Mutations | Without cancelling the tasks of a destroyed domain, the supervisor waited forever for the spinning task and the guest never returned to the prompt. Destroying only the named domain and not its subtree, or checking every task's slots against the supervisor's table, made the supervisor fail its checks. Host tests cover generations, the bounded tables and rights. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

No resource is charged or bounded yet, and the tree lives only as long as one boot-console program. Only the domain supervisor uses domain operations, and only its first task spawns. Rights cannot be attenuated when a capability is passed on.
