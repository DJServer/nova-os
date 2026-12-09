# Milestone 118 — Per-CPU placement acceptance

Built on `main` at `00a0245`. [ADR 0118](../adr/0118-per-cpu-placement.md) places ordinary tasks on the run queues of the APs that serve loans, instead of the BSP's queue:

- **APs.** Each AP takes its own queue's head first, then steals from another AP. It also takes work before it idles.
- **BSP.** The BSP's queue keeps the fixed tasks, restarted calls and programs that lend nothing. The BSP halts beside work queued on APs, and hands an ordinary task it ran to an AP at a tick or yield.

This is the eleventh step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Ordinary tasks wait on their APs' queues. | 64-tenant guest: 256 placements on APs. The APs took 246 slices from their own queues and stole 10. |
| No task bound to the BSP runs from an AP's queue. | The runtime check rejects a fixed task or a restart queued on an AP. The observer AP ran it 3197 times in the 64-tenant guest. Two mutations that broke this binding hung both guests. |
| The queues stay consistent. | Every runnable task is queued on exactly one CPU, and the queue lengths sum to the runnable tasks. The observer checks this under the lock. |
| Stealing respects the binding. | `CpuQueues::steal_among` steals only from the chosen queues. A new host test covers it. |
| The BSP halts beside AP work. | 64-tenant guest: the BSP idled 3 times and was woken 131 times by APs. The harness requires at least one wake per idle. |

## Reproduce

- `cargo xtask test-domains` and `cargo xtask test-tenants` run the four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | The first run exited 1: the one-vCPU guest repository scenario failed (see Findings). The second run exited 0, with all 246 host tests and every QEMU scenario passing. Both full runs predate the tenant wake rule, which a later `cargo xtask test-tenants` run passed.<br>Four-vCPU tenant guest: `AP loans: 241 slices of ordinary tasks ran on 2 APs; the APs served 1153 system calls, 821 of them heap changes, …` and `Task placement: 256 times an ordinary task was queued on an AP; APs took 246 slices from their own queues and stole 10; the BSP handed 0 running tasks to APs and took 0 from APs' queues.` Its observer checked 3197 snapshots, and 7170 of the lock's 23180 acquisitions waited.<br>The 256-vCPU guest reached the prompt in 24.3 s and the 16-vCPU guest in 3.1 s. |
| Mutations | Four of six mutations were caught:<br>- **Place on the BSP.** Every task queued on the BSP: both harnesses reported 0 own takes.<br>- **Steal from the BSP's queue.** APs took fixed tasks: both guests hung.<br>- **Restart on an AP.** Tasks with a call to restart on the BSP were placed on APs, which handed the call back each time: both guests hung.<br>- **Halt only on empty queues.** With AP work queued, the BSP spun instead of halting. Tenant guest: 3 idles, 2 AP wakes. The wake rule caught it.<br><br>Two survived:<br>- **No take before idling.** APs still take work after each slice, and the BSP offers it at its ticks. Only latency changes.<br>- **No hand-off.** Ordinary tasks that the BSP ran stayed on the BSP. The harnesses do not count where those slices ran. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **One-vCPU console interleaving.** The first full run failed the guest repository launch. The child's `guest repository` line was split around the parent's `Task wait: id=8 blocked` line. That guest has one vCPU, where placement never chooses an AP and every path is unchanged. The second full run passed. This is recorded as a timing flake in the console harness, not fixed here.
- **Offers exceed slices.** Own takes plus steals (256) exceed the lent slices (241). An offer of a task that the BSP still holds is given back unstarted.
- **Little stealing.** With two serving APs, homes keep most tasks on one AP. Stealing ran 3 to 10 times per guest.

## Scope

Every take still happens under the kernel lock and through the loan record. Calls that use devices, the RTC, user memory copies or buffer mappings still execute on the BSP. CPU accounting and guarantees per domain are roadmap items 8 and 9.
