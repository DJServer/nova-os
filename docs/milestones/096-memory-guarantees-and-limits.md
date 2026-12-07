# Milestone 096 — Memory guarantees and limits acceptance

Built on `main` at `885b3f0`. [ADR 0096](../adr/0096-memory-guarantees-and-limits.md) enforces the memory guarantees and limits of [ADR 0093](../adr/0093-tenant-resource-model.md) on the counters of [ADR 0095](../adr/0095-memory-accounting.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Admission control rejects guarantees the machine cannot back. | In the 48-frame tree, with 10 frames guaranteed to the system domain and 20 to the victim, the kernel refused an adversary guarantee of 19 frames with status 40. It also refused a guarantee above its limit with status 12, a limit above the root's and a change to the root. Teardown returned both guarantees, and a new tenant was then guaranteed all 38 frames. |
| A tenant that exhausts memory fails alone. | The adversary, with no guarantee, grew 8 heap pages and then received no memory, holding 18 frames. A one-page buffer for the system domain and a second adversary task were refused, and the refused spawn kept no frames. |
| The victim allocates its whole guarantee. | Started after the adversary had taken every unreserved frame, the victim task grew its heap to 20 frames. The next page failed with over limit (39). |
| Limits hold and quotas stay within the parent's. | The victim's limit stopped it at 20 frames. Tenant B's task limited its own subdomain, could not guarantee that subdomain a frame and could not configure its own domain. |
| The reserve holds at every depth. | The host tests check that a sibling without a guarantee cannot spend the reserve of another child below the same parent, as well as carving, limits and the return of guarantees. The kernel asserts after every charge that the frames in use and the unused guarantees fit the capacity. |
| Preserve earlier behavior. | The Milestone 094 and 095 phases of `run domains` and every other console, desktop, storage, network and SMP scenario pass with admission active. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree, capability, ledger and quota tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 180 host tests and 83 QEMU scenarios passed, the domains guest among them. |
| Mutations | Without the reserve, the adversary grew to the 16-page heap maximum and stopped for the wrong reason. Without the limit check, the victim passed its limit. Without carving against the parent's guarantee, tenant B guaranteed its subdomain a frame. Without admitting heap growth or a child's address space, the kernel stopped at its assertion that charges fit the capacity. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The 48-frame capacity applies only to the domain supervisor's tree. Other programs' trees hold every frame the allocator can supply, with no guarantees set. Kernel object counts are not yet bounded per domain, frames above a guarantee are not reclaimed later, and the quotas live as long as one boot-console program.
