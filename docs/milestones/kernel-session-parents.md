# Kernel acceptance — Parents beyond a program's first task

[Session parents decision](../adr/kernel-session-parents.md)

| Criterion | Verification |
| --- | --- |
| Only the Terminal gains `CHILDREN`, and what it runs cannot spawn. | `tests/tests/authority.rs`: the Terminal's grant, its program's authority, the grants it may not give, and that no other child holds `CHILDREN`. |
| The Terminal runs a program and shows its output in its window, not on the console. | `test-desktop`: `hello` in the probe image's Terminal, 37 bytes reported, the window rows `nova> hello` and `Hello from a RAM` checked on a screenshot, and the text absent from the serial log. `test-desktop-sdk`: the ordinary hello, which writes byte by byte, in the session's Terminal, with the same evidence. |
| A program that writes more than the buffer holds waits for the Terminal and loses nothing. | `test-desktop`: `hello flood` writes 100 lines, 7,100 bytes; the kernel reports all 7,100 bytes and at least one wait, and no line reaches the serial log. |
| What the Terminal runs makes no parent call. | The probe image's hello checks that spawn, package spawn, wait, read output, cancel, catalog names, console input and storage each return `TASK_DENIED`, or it exits with status 96. |
| Escape stops a program, and closing the Terminal stops the program it runs. | `test-desktop-sdk`: `notes` started in the session's Terminal is cancelled on Escape and collected, and the session stays open. `test-desktop`: closing the Terminal's window while it runs `notes` cancels that program before the desktop collects the Terminal. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo test --locked -p nova-tests --test authority`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 313 host tests passed, among them the 4 authority tests.
- `cargo xtask test-desktop` passed. In the probe image `hello` printed 37 bytes with no wait, and `hello flood` printed all 7,100 bytes after waiting 5 times (6 in an earlier run). In the session, the ordinary hello printed 37 bytes, and `notes` was cancelled on Escape with the session still open.
- The full `cargo xtask test` exited 0 in 860 s with 601 verification lines.
- Not verified: running an installed package from the Terminal.
