# Milestone 109 — Per-CPU run queues acceptance

Built on `main` at `cb1f7bf`. [ADR 0109](../adr/0109-per-cpu-run-queues.md) gives every CPU a FIFO run queue of task slots with constant-time operations and stealing. Ordinary tasks run from the BSP's queue, and the AP tasks run from per-CPU queues. It is the second step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Each CPU has its own run queue. | `smp::CpuQueues` holds one locked FIFO per CPU slot, 256 in all, with intrusive per-slot links and a set of CPUs with work. Host tests check FIFO order on separate CPUs, removal of the head, a middle slot and the tail, and that a slot is queued at most once. |
| Scheduling an ordinary task costs constant time. | The BSP scheduler pops its queue's head instead of scanning every slot after the current one. A task is runnable exactly when its slot is queued, which `slots::Tasks` asserts on every change. Every console, domain, tenant, storage, network and desktop scenario passes. |
| Idle CPUs steal work and tasks stay on their CPU. | With 256 vCPUs: `Run queue: 8 tasks finished 32 slices on 8 APs with 7 steals and 0 migrations; 48 frames reclaimed.` The batch starts on the first AP's queue, the woken APs steal from it, and each preempted task returns to the queue of the AP that ran it. The four- and eight-vCPU guests pass the same check. |
| Concurrent use loses no task. | Host test: eight threads take, requeue and steal 512 tasks of 20 slices each. Every task runs exactly 20 slices and never on two threads at once. A second test removes slots while four threads pop and steal 1000 slots, and each slot leaves the queues exactly once. |

## Reproduce

- `cargo xtask test-cpu-scale` and `cargo xtask test-cpu-topology` run the AP probes on 4, 8, 16 and 256 vCPUs. The serial logs are in `target/genesis/`.
- `cargo test -p nova-tests --test smp` runs the queue tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 208 host tests and every QEMU scenario passed. The four- and eight-vCPU guests reported `Run queue: 4 tasks finished 16 slices on 3 APs with 3 steals and 1 migrations; 24 frames reclaimed.` and `Run queue: 8 tasks finished 32 slices on 7 APs with 7 steals and 1 migrations; 48 frames reclaimed.` The 256-vCPU guest reached the prompt in 22.3 s. |
| `cargo xtask test-cpu-scale` | Exit 0, QEMU exit status 59 for both guests. The 256-vCPU guest reached the prompt in 25.1 s and the 16-vCPU guest in 3.2 s. |
| Mutations | Four mutations were caught. With runnable tasks left unqueued, `cargo xtask test-tenants` found no second prompt. With `take_runnable` leaving the slot queued, the kernel panicked with `slot already queued` in `cargo xtask test-domains`. With stealing disabled, the 256-vCPU guest reported `Run queue: kept the tasks reserved (no AP stole a task).` With the set of CPUs with work never cleared, host test `an_empty_cpu_steals_from_another_queue_first_in_first_out` failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still runs every ordinary task from its own queue. Serving ordinary tasks' system calls, IPC and revocation on the CPU that runs them, and then placing and balancing tasks across the per-CPU queues, remain for item 7.
