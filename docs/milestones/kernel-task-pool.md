# Kernel acceptance — Desktop clients in paged task slots

[Task pool decision](../adr/kernel-task-pool.md)

| Criterion | Verification |
| --- | --- |
| Eight windows open; a ninth does not. | The `test-desktop` launcher scenario opens a Notes window and five demo windows next to the two startup windows. It checks that the full launcher starts no task, closes the five again and reuses a closed window. Host tests fill all eight windows through the pointer and keyboard launchers and through a session. |
| Clients run in paged slots on the BSP. | The kernel logs the clients' tasks from slot 5 up. The runtime check refuses a pinned task on an AP queue, and the full `cargo xtask test` keeps every runtime check. |
| Clients keep their VFS access. | The Terminal scenario lists and reads `/data`. The Files scenarios create, edit, rename and delete there. |
| Argument lines come from any caller memory. | With eight windows the server's argument line lay below its stack's top page, and every client spawn failed with status 12 until the copy changed. With the change the desktop scenarios start every client. |
| The shared window holds eight surfaces. | Host tests reserve the whole 64-page window. The launcher scenario maps eight 4-page surfaces at once. |

## Reproduce

- `cargo test --locked -p nova-tests`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 309 host tests passed.
- `cargo xtask test-desktop` passed every scenario, among them `Desktop launcher: eight clients, capacity limit and independent slot reuse verified.` The clients' tasks were logged from slot 5 up.
- The buffer supervisor filled its 64-page window with a 2-page, a 1-page and fifteen 4-page buffers, and the sixteenth was refused.
- The full `cargo xtask test` exited 0 in 719 s with 598 verification lines.
