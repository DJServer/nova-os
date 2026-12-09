# Milestone 117 — AP heap calls acceptance

Built on `main` at `3ef27ad` and rebased onto `66dfcc9`, which adds the design principles and agent rules. [ADR 0117](../adr/0117-ap-heap-calls.md) serves lent tasks' heap growth and shrinking on the AP that runs them. The frame window is used from any CPU under the kernel lock and the bootstrap root. The AP unpins the task's root on itself for the edit, keeps the task's execution, and resumes the slice. This is the tenth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| APs serve heap calls. | 64-tenant guest: `the APs served 616 system calls, 418 of them heap changes`. Milestone 116 served 203 calls and no heap changes in the same scenario. |
| Heap calls on APs keep their accounting. | The grower, the adversaries and every tenant check their domains' frame charges as before. The kernel asserts that each growth took exactly the frames its domain admitted. |
| The task resumes under its own root. | The tenant harness requires that no lent slice faulted. |
| The window is safe on any CPU. | It is used only under the kernel lock, and each mapping invalidates its page on the mapping CPU. Without that invalidation, both guests failed. |

## Reproduce

- `cargo xtask test-tenants` and `cargo xtask test-domains` run the four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 245 host tests and every QEMU scenario passed. Four-vCPU tenant guest: `AP loans: 142 slices of ordinary tasks ran on 2 APs; the APs served 616 system calls, 418 of them heap changes, 54 slices ended at a served yield and 61 at a served mailbox wait; 14 system calls and 0 faults restart on the BSP, 1 of the calls given back for a recall; 13 slices were preempted; the BSP recalled 1 running and cancelled 0 offered, and idled 0 times beside lent tasks, woken 0 times by APs and 0 times by the PIT.` Its observer checked 3684 snapshots, and 7051 of the lock's 21522 acquisitions waited. The domain guest's heap steps ran on the BSP. The 256-vCPU guest reached the prompt in 22.5 s and the 16-vCPU guest in 3.2 s. |
| Mutations | Five of five mutations were caught:<br>- **No root switch.** With the AP mapping the window under the task's root, the tenant guest missed its second prompt.<br>- **Keep the pin.** With the task's root still pinned, the edit guard refused the change, and the tenant guest missed its second prompt.<br>- **Recall itself.** With the AP calling back its own lent task, it waited on its own slice, and the tenant guest missed its second prompt.<br>- **No window invalidation.** Without the local invalidation after each window change, both guests missed their first prompt.<br>- **Stay on the bootstrap root.** With the slice resumed under the bootstrap root, the task faulted and its calls restarted on the BSP. The first harness passed, because 3 heap changes were still served. The no-fault rule caught it. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **A weak first check.** Requiring one served heap change let a task that faulted after every call pass. The tenant harness now requires no faults on APs, which held in every earlier run.
- **The wake rule of Milestone 116.** One full run's domain guest had 9 AP wakes against 7 idle PIT ticks, close to that rule's threshold. The rule now requires at least 2 AP wakes, more than half the idle ticks. A missing acknowledgement still fails it, because it lets only the first wake through.
- **The domain guest's heap steps.** They ran on the BSP in these runs, because the supervisor's own steps and tenant C's growth are not lent while they run.

## Scope

Calls that use devices, the RTC, user memory copies or buffer mappings still execute on the BSP. Mapping buffer and mailbox record pages from APs needs an object-page shootdown. Per-CPU frame windows wait for allocation to leave the single kernel lock.
