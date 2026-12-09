# Milestone 119 — AP object calls acceptance

Built on `main` at `b6d179a`. [ADR 0119](../adr/0119-ap-object-calls.md) serves lent tasks' calls on their APs:

- **Mailbox calls.** Create, grant and destroy.
- **Domain calls.** Query, usage, quotas and release.

Any CPU may now map and unmap object pages under the kernel lock. A lazy shootdown protects the BSP: it reloads its root before it next touches object memory, if an AP unmapped an object page since its last view. This is the twelfth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| APs serve object calls. | 64-tenant guest: 452 of 1861 AP-served calls were object calls. Calls that restarted on the BSP fell from 18 to 3. |
| Object pages unmapped on APs reach the BSP's view. | The hoarder churns 64 mailboxes from its AP. `APs unmapped 64 object pages, and the BSP flushed stale translations 64 times`. |
| Flushes happen only after AP unmaps. | The harness rejects more flushes than unmaps. Without the recorded view, the BSP flushed 7088 times and the harness failed. |
| A reused record page carries no old data. | Each churned mailbox has a new handle and an empty record. |
| Accounting holds. | The mailbox create and destroy lines match the churn. Teardown returned every frame, and the domain usage assertions held. |

## Reproduce

- `cargo xtask test-tenants` runs the 64-tenant guests, including the four-vCPU guest. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 246 host tests and every QEMU scenario passed.<br>Four-vCPU tenant guest: `AP loans: 269 slices of ordinary tasks ran on 2 APs; the APs served 1861 system calls, 1010 of them heap changes and 452 object calls, 77 slices ended at a served yield and 128 at a served mailbox wait; 3 system calls and 0 faults restart on the BSP, …`. Its observer checked 3299 snapshots, and 8071 of the lock's 23448 acquisitions waited.<br>The 256-vCPU guest reached the prompt in 20.9 s and the 16-vCPU guest in 3.1 s. |
| Mutations | Four of five mutations were caught by the four-vCPU tenant guest:<br>- **No unmap count.** The harness saw 0 unmaps.<br>- **Object call on the task's root.** The frame window refused to map, and the guest missed its second prompt.<br>- **Object calls restart on the BSP.** 0 object calls were served.<br>- **View not recorded.** 7088 flushes for 64 unmaps.<br><br>One survived:<br>- **No flush on the BSP.** The count moved, but the BSP did not reload its root. QEMU's TCG never served the BSP a stale object translation in this scenario, so nothing observable went wrong. The flush is required by the architecture, not shown necessary by this test. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Remaining restarts.** Before this milestone, a temporary histogram counted the calls that still restarted on the BSP:
  - 64-tenant guest: mailbox create 15, domain usage 2 and yield 1. The yield was given back for a recall.
  - Domain guest: task exits 4, domain query 2, domain create 1 and console write 1.

  The histogram was removed after the measurement.
- **The stale-translation hazard is not observable in TCG.** A test that shows it would need hardware, or a scenario where the BSP caches a record's translation just before an AP unmaps it.

## Scope

Buffer calls, domain creation and destruction, spawning, task exits, console writes and device calls still execute on the BSP. Buffers and domain records can use the same shootdown next.
