# Milestone 099 — Kernel object memory acceptance

Built on `main` at `72d47a7`. [ADR 0099](../adr/0099-kernel-object-memory.md) is the first part of roadmap item 6, kernel object scale, under [ADR 0098](../adr/0098-target-server-profile.md). It keeps domain records in kernel object pages charged as frames to the parent and raises the tree to 1024 domains.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Domain records come from frames charged to their domain. | Each created domain's record lives in its own kernel object page, and its parent is charged one frame and one domain entry. Tenant A held 11 frames: its subdomain's 10-frame task and the subdomain's record. The usage cross-check counts one frame per domain created below the queried domain. |
| The domain table reaches the ceiling of ADR 0098. | The tree holds 1024 domains, so the Domains capacity is 1022. In the 48-frame test tree, one tenant held 38 domains in 37 record frames, and creation stopped with no memory (4) when the tree held all 48 frames. A host test fills the tree to 1024. |
| Depth is bounded. | A chain of 8 domains below the root was built, and a ninth level was refused with busy (3). A host test checks the same limit. |
| Tree operations cost no more than the depth. | Charges, uncharges and quota changes refresh only the domain and its ancestors. A host test applies 4000 random operations and compares every incremental reserve with one counted from scratch. |
| An adversary still cannot take guaranteed entries. | Inside a pool limited to 6 domains, the adversary stopped with busy after 2 subdomains, with a free capability slot and more than 1000 free table entries. The victim then created its 2 guaranteed subdomains. Admission now checks the reserve against every ancestor whose limit is below the capacity. |
| Teardown returns every record. | Destroying the scale tenant removed 38 domains and returned 37 frames, and the chain's destroy removed 8. Records are freed leaves first after their tasks are cancelled, and the kernel asserts that each holds nothing. At program end the tree must hold nothing and keep only the permanent domains. |
| Preserve earlier behavior. | The Milestone 094 to 097 phases of `run domains` pass with the record frames counted. Every other console, desktop, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree, capability, quota and resource tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0, after replacing a modulo test with `is_multiple_of`, which clippy required. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. The first run failed at the first create with busy. The store had treated a mapped, zeroed page as a filled slot. It now tracks filled slots in a bitmap. |
| `cargo xtask test` | Exit 0. All 189 host tests and every QEMU scenario passed. |
| Mutations | Three mutations were caught. Without the ancestor reserve check, the host test of a limited parent failed and the adversary took the victim's guaranteed domain. Without the record frame charge, the kernel stopped at its usage cross-check. With the depth limit one level deeper, the host depth test failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only domain records moved. Tasks, capabilities, buffers, grants and mailboxes are still fixed tables, and each task still has four capability slots. A record takes a whole page. The 64-tenant scenario with running tasks waits for the later parts of item 6.
