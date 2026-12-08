# Milestone 111 — Kernel lock acceptance

Built on `main` at `b792303`. [ADR 0111](../adr/0111-kernel-lock.md) puts the ordinary task runtime behind a fair kernel lock that any CPU can take. It keeps the current task per CPU slot and serializes formatted console writes between CPUs. It is the fourth step of roadmap item 7 and prepares ordinary tasks to run on APs.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Any CPU reaches the runtime only under the kernel lock. | `RUNTIME` is a `smp::KernelLock`. Every read and change, publication at program start and removal at the end take it with the running CPU's slot. Every console, domain, tenant, storage, network and desktop scenario passes through it. |
| A nested acquisition fails instead of deadlocking. | The lock panics with `kernel lock re-entered on its holder`. A host test checks the panic, and the full test runs without one. |
| The lock excludes concurrent CPUs. | Host test: four threads take the lock 80,000 times, never overlap and leave an exact count. In QEMU, an AP checks the runtime's scheduling invariants under the lock while the BSP runs programs. With four vCPUs and 64 tenants: `Runtime lock: AP 1 checked 7431 snapshots of up to 66 live and 65 runnable tasks; the kernel lock was taken 45850 times, 13146 after waiting.` |
| Scheduling state is per CPU. | The runtime keeps the current task of each of the 256 CPU slots. Root switches, execution claims, pins, trap identification and retirement use the running CPU's slot. The observer checks that every CPU's current task is live and owned by that CPU. |
| Console lines from different CPUs stay whole. | Formatted writes hold the COM1 transmit lock. The observer's `Runtime lock: AP 1 observes the program.` arrives while the BSP writes the program's lines. The harness requires it whole and exactly once on 4, 8, 16 and 256 vCPUs and in the four-vCPU tenant guest. |

## Reproduce

- `cargo xtask test-tenants` runs the four-vCPU tenant guest. `cargo xtask test-cpu-topology` and `cargo xtask test-cpu-scale` observe the task demo on 4, 8, 16 and 256 vCPUs. The serial logs are in `target/genesis/`.
- `cargo test -p nova-tests --test smp kernel_lock` runs the lock tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 217 host tests and every QEMU scenario passed. After the task demo, the four- and eight-vCPU guests reported 100 and 102 snapshots, and after the buffer supervisor 195 and 201. The 16- and 256-vCPU guests reported 112 and 505 snapshots after the task demo. The four-vCPU tenant guest reported the line above. The 256-vCPU guest reached the prompt in 21.8 s and the 16-vCPU guest in 3.1 s. An earlier full run failed on the mailbox test race described below. |
| Mutations | Five mutations were caught:
- With the ticket wait removed, so that the lock no longer excluded other CPUs, the four-vCPU tenant guest printed no successful observer report.
- With the re-entry check removed, host test `a_nested_acquisition_panics_instead_of_deadlocking` deadlocked until the 300 s timeout.
- With the observer never told to stop, the 256-vCPU guest did not return to the prompt after the task demo.
- With execution claimed for another CPU's slot, `cargo xtask test-domains` stopped before its second prompt.
- With the COM1 transmit lock removed, the four-vCPU tenant guest printed `Runtime lock: AP Scheduler: PIT IRQ0 at 1 observes the program.`, and the harness rejected it as garbled. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Findings

- **Stack overflow.** The runtime takes 32 to 64 KiB of the BSP's 64 KiB kernel stack. An early version moved it into the lock through stack copies. The overflow raised no fault, but corrupted memory made the root domain's frame quota 55 instead of 29447. Program start now builds the runtime in its locked slot. A guard against silent kernel stack overflow is still missing.
- **Mailbox test race.** Since Milestone 104, the domain supervisor's check that a full mailbox refuses a second value could fail if a timer tick let the echo task receive between the two sends. The first full run hit it. The supervisor now fills the mailbox before it spawns the echo task.

## Scope

Ordinary tasks still run only on the BSP. Running them on APs requires per-CPU current-task lookup in the trap paths, per-CPU frame windows, a shootdown for object-page unmapping and the BSP's drivers kept on the BSP. That work remains for item 7.
