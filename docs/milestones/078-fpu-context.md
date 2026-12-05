# Milestone 078 — User x87 and SSE context acceptance

Built on `main` at `42ff37fe4672875f662abcdb8fbc7fe6f8d9fb19`. [ADR 0078](../adr/0078-fpu-context.md) defines the register image and ownership rules.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A fresh task starts with an initialized floating-point context. | User assembly checks the x87 control, status, tags and register data, MXCSR and all 16 XMM registers before using them. A replacement service repeats the same checks after a fault and restart. |
| Preserve state during synchronous dispatch and preemption. | Two tasks use distinct values in x87, XMM0 and XMM15 and distinct rounding modes in x87 and MXCSR. Each verifies its own values after returning from gates and after the scheduler resumes it. The timer harness also checks alternating switches, separate roots and reply 42. |
| Preserve a blocked task's state. | Blocking IPC probes check the selected registers and control words across wait and wake, including a faulted service and a fresh replacement returning reply 100. The cancellation case removes its sleeping service and completes the client. |
| Preserve project-wide behavior. | Run formatting and Clippy, the host suite, the full QEMU suite and the ordinary boot and image build. |

## Reproduce

- `cargo xtask test-fpu-context` runs the five focused guests. Their serial logs are `target/genesis/user-fpu-probe.128.serial`, `target/genesis/scheduler-probe.128.serial`, and `target/genesis/ipc-wait*-probe.128.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-05, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The focused guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, host Clippy, and freestanding kernel and user checks passed. The larger fixed-size context required local Clippy expectations on three variants that hold a full context inline. |
| `cargo xtask test-fpu-context` | Exit 0. Synchronous dispatch exited 41. Timer scheduling alternated 17 times and exited 51. Blocking IPC, fault and restart, and cancellation each exited 53. |
| `cargo xtask test` | Exit 0. All 118 host tests and 81 QEMU scenarios passed. The ordinary no-VGA guest retired all four tasks, returned replies 42 and 118, halted at CPL 0 with interrupts masked, and exited 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The BSP runs all user tasks. The register image covers legacy x87, MMX and SSE state. AVX-class state and scheduling on APs remain separate work. QEMU validates the switching path. Physical CPU validation remains open.
