# Milestone 081 — Cross-CPU run queue and wakeups acceptance

Built on `main` at `ca7fdfb7f092d6dddb65557ae887402d68798b8e`. [ADR 0081](../adr/0081-cross-cpu-run-queue.md) defines the queue, the idle set and the wakeup order.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The queue neither loses nor duplicates tasks under contention. | Host tests check FIFO order, capacity and wraparound. In a contention test, four threads pop and requeue eight tasks 80,000 times between them. Every slice is counted and all eight tasks remain. |
| An idle CPU cannot miss a queued task. | A host consumer halts only through the announce-and-check protocol while a producer pushes 50,000 tasks. Dropping the re-check after the announcement makes the test report a lost wakeup after 12 tasks. Concurrent producers take distinct idle CPUs. |
| Idle APs wake for queued work and share it. | The four- and eight-vCPU guests queue one task per CPU slot. Every AP takes part, and each task runs four slices, three of them ending in timer preemption. |
| Preempted tasks resume on other APs with their state. | Each task's registers, XMM1 and loop progress survive across slices. Every guest records at least one migration. The BSP never runs a queued task. |
| Tasks leave no references. | After all tasks exit, the BSP retires them and reclaims 24 or 48 frames. |
| The kernel reports a broken wakeup path. | With idle announcements removed, the four-vCPU guest printed `Run queue: kept the tasks reserved (tasks did not finish).` and the test failed. |
| Preserve ordinary boot and earlier SMP probes. | The one-vCPU, missing-RSDP and incomplete-shootdown guests skip the queue and finish the task demo. The Milestone 076–080 probes are unchanged. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the host SMP tests.
- `cargo xtask test-cpu-topology` runs the five focused QEMU cases. Results are in `target/genesis/serial-console-probe.cpu-topology-{4,8}.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The focused guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. All twelve host tests passed. |
| `cargo xtask test-cpu-topology`, six runs | Exit 0 each time. The four-vCPU guest printed `Run queue: 4 tasks finished 16 slices on 3 APs with N migrations; 24 frames reclaimed.` with N between 3 and 7. The eight-vCPU guest printed `Run queue: 8 tasks finished 32 slices on 7 APs with N migrations; 48 frames reclaimed.` with N between 15 and 21. |
| `cargo xtask test` | Exit 0. All 125 host tests and 81 QEMU scenarios passed. Its SMP guests recorded 7 and 20 migrations. The ordinary no-VGA guest retired all four tasks, returned replies 42 and 118, halted at CPL 0 with interrupts masked, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the startup probe queues tasks. The BSP still schedules ordinary tasks and serves every system call. One shared queue serves all APs. Per-CPU queues, system calls on APs and moving the BSP's tasks onto the queue remain open.
