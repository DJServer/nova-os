# Desktop acceptance — Recovery and console fallback

Start the desktop with `run desktop`. The console supervises the desktop until it exits or its restart budget is exhausted. [Recovery decision](../adr/gui-desktop-recovery.md)

| Criterion | Verification |
| --- | --- |
| Recover an interactive desktop after a server exception. | QEMU saves Contrast and creates a folder through Files, then faults the server with the third client open. Before the first retry, one display grant, three clients and three buffers are retired. The fresh desktop shows Contrast before opening Settings and can reopen the previously committed folder through Files. |
| Recover when the server reports an error. | The next failure returns status 2 with three clients open. QEMU checks the same resource cleanup and the second restart in the common budget. Both initial clients draw in the restarted session. |
| Return usable screen and input after exhausting the budget. | On the third failure the console paints the framebuffer and reports how to continue. QEMU sends `version` through PS/2, verifies the response and captures the console. |
| Reset the budget for an explicit relaunch. | A manual `run desktop` in the same guest gets a new first retry. The restarted session closes normally on Escape and `halt` exits the guest. |

## Reproduce

- `cargo xtask test-desktop-recovery` writes `target/genesis/serial-console-desktop-probe.desktop-recovery.serial` and the associated PPM captures. It is also part of `cargo xtask test-desktop` and `cargo xtask test`.
- `cargo xtask check` verifies formatting, Clippy and the freestanding check matrix.

## Observed results

2026-12-10, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The recovery guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask test-desktop-recovery` | Exit 0. QEMU exited 59 after `halt`. The exception used restart 1, the server exit with status 2 used restart 2, and the next exit with status 2 restored the console. The test checked each retirement and captured the mounted Files folder, restored theme and console response to `version`. A manual relaunch used a fresh restart 1 and closed normally. |
| `cargo xtask check` | Exit 0. Formatting, Clippy and the freestanding check matrix passed. |
| `cargo xtask test-desktop` | Exit 0. The original exception-only restart scenario, window and client regressions, Files, Settings and the new recovery scenario passed. |
| `cargo xtask image` | Exit 0. Built the 16 MiB `target/genesis/novaos.img`. |
| `RUST_TEST_THREADS=1 cargo xtask test` | Exit 0 on `c5bf86b`. All 257 host tests and 95 QEMU scenarios passed. The ordinary headless boot retired four tasks, returned replies 42 and 118, and reached `CPL=0 HLT=1 IF=0`. Local network fixtures listened on `127.0.0.1`. |

The first test run reached the recovered session but selected the wrong directory row in the alphabetically sorted Files fixture. The corrected scenario selects the saved folder and verifies its path on the framebuffer.
