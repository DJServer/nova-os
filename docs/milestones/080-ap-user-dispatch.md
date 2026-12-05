# Milestone 080 — User slices on application processors acceptance

Built on `main` at `7e6ff82fecb2cbf1bd807c5478569434b7fcdcae`. [ADR 0080](../adr/0080-ap-user-dispatch.md) defines the slice lifecycle and the AP ring-three gates.

## Criteria

| Criterion | Evidence |
| --- | --- |
| An AP enters ring three in a task's address space and returns on a system call. | The four- and eight-vCPU guests run the probe task on AP 1. It checks its clean FP image, loads register and XMM markers, and calls the kernel. The BSP takes over the suspended task and finds the call's RAX, the markers and XMM0 and XMM15 in the saved context. |
| The AP's local timer preempts ring-three code, and the task resumes on another AP. | AP 2 resumes the task after the BSP edits its return status. The task zeroes the GS base and spins until AP 2's one-shot timer stops it. The saved loop counter is nonzero, its RIP has moved and the markers survive. AP 1 then resumes the task, which leaves the loop, checks its own state and reaches its exit call. |
| A user fault on an AP ends only that task's slice. | Resumed after its exit call, the task reads `0xffffffff80000000`. AP 1 reports #PF with a user-read error code and that CR2. Both APs then answer another command. |
| A slice leaves no reference to the task. | After every slice the task has no owner and no resident CPU. The BSP claims it between slices, then retires it and reclaims its six private frames. |
| Preserve ordinary boot and task lifecycle behavior. | The one-vCPU, missing-RSDP and incomplete-shootdown guests skip the probe and finish the task demo. The full suite keeps every earlier guest. |

## Reproduce

- `cargo test --locked -p nova-tests --test smp` runs the host mailbox, residency, ownership and fault-classification tests.
- `cargo xtask test-cpu-topology` runs the five focused QEMU cases. The probe's results are in `target/genesis/serial-console-probe.cpu-topology-{4,8}.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The focused guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test smp` | Exit 0. All eight host tests passed. |
| `cargo xtask test-cpu-topology` | Exit 0. Both SMP guests printed `AP user dispatch: AP 1 returned a system call, AP 2 preempted the task by timer, AP 1 resumed it to exit.` and `AP user dispatch: user #PF at 0xffffffff80000000 isolated on AP 1; 6 frames reclaimed.` All five guests completed the task demo and exited 59 after `halt`. |
| GS mutation | With the GS base rewrite removed from the user entry, AP 2 stopped at the timer interrupt and the guest printed `AP user dispatch: kept the task reserved (AP root acknowledgement timed out).` |
| `cargo xtask test` | Exit 0. All 121 host tests and 81 QEMU scenarios passed. The ordinary no-VGA guest retired all four tasks, returned replies 42 and 118, halted at CPL 0 with interrupts masked, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP still owns the scheduler, the run and service queues and every ordinary task. Only the startup probe runs user code on APs, and an AP serves no system call itself. Cross-CPU run queues, wakeups and system-call service on APs remain open.
