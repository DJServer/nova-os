# Kernel acceptance — The desktop session's init

[Desktop session init decision](../adr/kernel-desktop-session-init.md)

| Criterion | Verification |
| --- | --- |
| Only the session's init can start a desktop server, which leads its session with the server's authority; no child of the server leads or starts a server. | Host test `only_the_session_init_starts_a_desktop_server_and_nothing_else`. |
| `run desktop` starts the init, which starts the server; the desktop opens empty and closes to the console. | `cargo xtask test-desktop`, `cargo xtask test-desktop-boot`. |
| A faulting server restarts twice, then the console returns to its prompt, and a fresh run has a fresh budget. Each failure retires the server, its clients, buffers and display grant first. | The `desktop` restart and `desktop-recovery` scenarios of `cargo xtask test-desktop`. |
| Every other scenario keeps its behaviour. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test authority`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-12 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 351 host tests passed.
- `cargo xtask test-desktop` passed with 82 verification lines. The serial log shows `Task spawn: id=2 executable=0` from task 1, `Display attach: task=5`, and on a fault `Task child: id=2 faulted` followed by the init's `Desktop faulted; restarting (1 of 2).`
- `cargo xtask test-desktop-boot`, `test-desktop-sdk` and `test-shell` passed.
- The full `cargo xtask test` exited 0 in 910 s with 634 verification lines.
