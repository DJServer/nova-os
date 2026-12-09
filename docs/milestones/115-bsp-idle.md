# Milestone 115 — BSP idle acceptance

Built on `main` at `8c9c82e`. [ADR 0115](../adr/0115-bsp-idle.md) lets the BSP idle beside lent tasks when its own task stops and nothing is queued, instead of calling a lent task back to run it. The BSP leaves the stopped task's root and execution, and polls the run queue with interrupts masked. Every 256 polls, or as soon as a task is queued, it rechecks under the kernel lock. This is the eighth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The BSP idles instead of calling a lent task back. | Four-vCPU domain guest: `idled 7 times beside lent tasks`. In Milestone 114, the same step called the relay back every time. |
| Lent tasks keep their work on their APs. | The relay's waits are served on its AP: `9 at a served mailbox wait`, where Milestone 114 served none. The domain guest's lent slices rose from 49 to 105. |
| A deadlock is still broken. | The relay step's wait on a mailbox that no task sends to still ends empty, and every domain and tenant step completes. |
| The report counts idles. | The loan report carries the idle count. The four-vCPU domain harness requires idles and served waits. |

## Reproduce

- `cargo xtask test-domains` and `cargo xtask test-tenants` run the four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 238 host tests and every QEMU scenario passed. Four-vCPU domain guest: `AP loans: 105 slices of ordinary tasks ran on 2 APs; the APs served 105 system calls, 84 slices ended at a served yield and 9 at a served mailbox wait; 6 system calls and 0 faults restart on the BSP, 2 of the calls given back for a recall; 6 slices were preempted; the BSP recalled 7 running and cancelled 0 offered, and idled 7 times beside lent tasks.` Four-vCPU tenant guest: 149 slices, 211 calls served, 64 at a served mailbox wait, 13 calls restarted, and no idles, because other echo tasks are queued whenever the supervisor waits. Its observer checked 3327 snapshots, and 6193 of the lock's 20356 acquisitions waited. The 256-vCPU guest reached the prompt in 33.0 s and the 16-vCPU guest in 9.0 s; see [Findings](#findings). |
| Mutations | One of three mutations was caught:<br>- **Never idle.** With lent tasks ignored, the BSP answered the supervisor's reply wait with empty while the relay still ran, and the four-vCPU domain supervisor did not complete.<br>**Survived: keep the current task.** Without leaving the stopped task's root and execution, every test passed. No answered waiter was offered to an AP while the BSP still held it.<br>**Survived: no recheck under the lock.** With the idle loop waiting only for a queued task, every test passed. In every run, an idle period ended with a queued task, and never with the last lent task parking. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Recalls that remain.** The BSP still recalls lent tasks to change, retire or run them. In the domain guest it recalled 7 running tasks, against 10 in Milestone 114.
- **CPU-scale timing varies on this host.** The 256-vCPU guest reached the prompt in 25.0–33.0 s over four runs of this branch, and in 26.1 s on `main` at `8c9c82e` in between. Milestone 114 recorded 21.3 s. That guest runs no lendable program, so this milestone does not change its path. The 16-vCPU guest took 3.3 s when run alone, against 9.0 s inside the full run.
- **Uncovered: the idle paths.** See the surviving mutations. Neither the parking of the last lent task during an idle period nor an AP offered the stopped task occurred in these scenarios.

## Scope

The idle BSP spins with interrupts masked, so it burns its CPU and delays its PIT tick. A halting idle context, and per-CPU queues that let APs take queued tasks themselves, remain for item 7 and CPU time accounting. Calls that use the frame window, devices or the RTC still execute on the BSP.
