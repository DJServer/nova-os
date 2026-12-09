# Milestone 120 — AP exits acceptance

Built on `main` at `e1df4dc`. [ADR 0120](../adr/0120-ap-exits.md) retires a domain supervisor's exiting children on the AP that runs them. The exit is served on the AP's kernel stack. The AP leaves the task's root, consumes the loan, and runs the BSP's retirement and completion. The milestone also makes the idle BSP run work still queued on an AP before it idles. This is the thirteenth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Children exit on their APs. | Four-vCPU domain guest: 1 to 3 served exits per run. The harness requires at least one. |
| Retirement is complete. | Each child's frames, object pages and capability table returned, and the BSP flushed after the AP's unmaps. Its parent's wait was answered, and its slot was collected. The domain scenario's teardown and frame accounting held. |
| Slices stay accounted. | The loan report's identity includes served exits. |
| The exit does not overflow the interrupt stack. | Serving the exit on the interrupt stack hung the guest, so it is served on the kernel stack. |
| The BSP does not idle beside queued work. | It runs a task still queued on an AP before it idles. |

## Reproduce

- `cargo xtask test-domains` runs the domain guests, including the four-vCPU guest. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | **First run after the BSP change:** exit 1. A host test failed (see Findings).<br>**Rerun:** exit 0. All 246 host tests and every QEMU scenario passed.<br>**Four-vCPU domain guest:** `AP loans: 46 slices of ordinary tasks ran on 2 APs; the APs served 47 system calls, 3 of them heap changes and 2 object calls, 20 slices ended at a served yield, 9 at a served mailbox wait and 1 at a served exit; 7 system calls and 0 faults restart on the BSP, …`.<br>**Scale:** the 256-vCPU guest reached the prompt in 25.1 s and the 16-vCPU guest in 3.2 s.<br>**Earlier full run, before the BSP change:** exit 0, with 3 served exits. |
| Mutations | Run on the four-vCPU domain guest before the BSP change. Four of five were caught:<br>- **Exit on the interrupt stack.** The guest hung.<br>- **Exits restart on the BSP.** The harness saw no served exit.<br>- **Keep the execution.** Retirement refused the task, and the guest hung.<br>- **No collection.** The parent's later domain teardown line was missing.<br><br>One survived:<br>- **No BSP wake after an exit.** The AP's next settle already wakes the BSP, so the wake was redundant. It was removed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **The interrupt stack is small.** The first version served exits on it, overflowed it, and hung with the kernel lock held. Heap and object calls still run there, and their margin was not measured.
- **The BSP idled beside queued work.** One domain run lost the adversary's report. The adversary waited on a busy AP's queue while the BSP halted, and the supervisor destroyed it before the report printed. The BSP now runs work still queued on an AP before it idles. Three domain runs and the full rerun passed after the change, and in all of them the BSP took nothing from AP queues. The path that the failing run needed was not exercised again.
- **A flaky host test.** `channel::concurrent_cpus_exchange_messages_without_lost_wakeups` failed once in the full test: `a wakeup was lost` after its 30 s deadline, and a reply status of 4. Run alone in a loop, it failed 15 of 300 times on this branch and 13 of 300 at `00a0245` (Milestone 117), before these milestones changed anything it uses. That test covers the AP IPC channel of ADR 0110. A follow-up fix found the cause in the test itself, not the channel. An echo task's receive after its client closed ends at once with CLOSED, without parking first, as the channel specifies and the kernel's AP task probe handles. The test asserted OK for every immediate reply. It now ends such an echo task. It passed 1000 of 1000 loop runs, and a panic placed in the new branch failed 10 of 300 runs, which confirms that branch is the old failure.

## Scope

Faults of lent tasks, exits of programs that do not supervise domains, children with TCP streams, and the first task's exit still execute on the BSP. So do buffers, domain creation, spawning, console writes and device calls.
