# Milestone 082 — System calls from AP tasks acceptance

Built on `main` at `8a99932418a6c17a50d7491e8118b4f125907dfa`. [ADR 0082](../adr/0082-ap-system-calls.md) defines how an AP settles a call and what it forwards to the BSP.

## Criteria

| Criterion | Evidence |
| --- | --- |
| An AP settles a call while it still owns the task. | The AP sets the status after unpinning the task's root and before releasing execution. It queues the task only after the release, and the BSP claims a forwarded task before it changes the status. |
| APs serve only capability-free calls. | Host tests classify yield, every other task-control operation, IPC, service, console and exit calls, and unknown vectors. Each guest task's three yields return `TASK_OK`, and its spawn request returns `TASK_DENIED`. |
| The BSP serves console writes from AP tasks. | Every task writes nine bytes. The BSP accepts eight, rejects the BEL byte with `CONSOLE_INVALID_BYTE` and prints `AP task N console: hello N` once per task. The task sets RAX to its marker before each write, so a write the BSP leaves unanswered fails the task. |
| Lines stay whole while tasks move between APs. | The four- and eight-vCPU guests print one complete line per task, in varying task order, from tasks that ran on three and seven APs. |
| Every slice ends in a call or an interrupt. | Each task's slices equal its fourteen calls plus its interrupted slices. Each task exits with its marker in RAX, RBX and XMM1. |
| Wake IPIs during a slice are harmless. | With the wake vector treated as a failure, one of two runs printed `AP system calls: kept the tasks reserved (a task stopped unexpectedly).` and the test failed. |
| Tasks leave no references. | The BSP retires every task and reclaims 24 or 48 frames. |
| Preserve ordinary boot and earlier SMP probes. | The one-vCPU, missing-RSDP and incomplete-shootdown guests skip the AP probes. The BSP console gate now uses the shared byte rule, and the ordinary guests are unchanged. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the host SMP tests.
- `cargo xtask test-cpu-topology` runs the five focused QEMU cases. Results are in `target/genesis/serial-console-probe.cpu-topology-{4,8}.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The focused guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. All sixteen host tests passed. |
| `cargo xtask test-cpu-topology`, three runs | Exit 0 each time. The four-vCPU guest printed `AP system calls: 4 tasks on 3 APs; the APs served 12 yields and denied 4 spawns; the BSP served 36 console writes and rejected 4; N slices interrupted; 24 frames reclaimed.` with N between 0 and 2. The eight-vCPU guest printed the same totals for 8 tasks on 7 APs, with 24 yields, 72 writes and 48 frames, and N between 0 and 1. |
| `cargo xtask test`, two runs | The first run failed in the signed-repository guest, which reported `Repository: secure entropy or guest UTC clock unavailable.` That guest uses only BSP calls this milestone does not change, and `cargo xtask test-vfs-packages` then passed. The second run exited 0. All 129 host tests and 81 QEMU scenarios passed. Its SMP guests reported 0 and 1 interrupted slices and the expected call totals. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the startup probe queues tasks, and the BSP serves forwarded calls by polling while the probe runs. Ordinary tasks, IPC and every capability stay on the BSP. Moving ordinary tasks onto the queue, interrupt-driven service and per-program console permissions on APs remain open.
