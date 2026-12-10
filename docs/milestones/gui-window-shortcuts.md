# Desktop acceptance — Keyboard window shortcuts

[Window shortcuts decision](../adr/gui-window-shortcuts.md)

| Criterion | Verification |
| --- | --- |
| Switch in both directions and preserve window state. | QEMU restores a minimized SDK window with Alt+Tab, cycles to Demo, then returns with Alt+Shift+Tab. The package retains its counter and the desktop uses the same three client tasks. |
| Keep typed input scoped to the focused window. | QEMU sends a character and Space to Demo and reads its pixels. The SDK counter remains at 2 after switching back. Apps consumes shortcuts while open and Escape returns input to Notes. |
| Close through the existing window lifecycle. | QEMU runs the SDK close callback after Alt+F4 and collects the client. The Desktop probe uses Alt+F4 to force a pending close, and the older SDK package closes immediately. |
| Keep the modifier and display contracts bounded. | Host tests cover both Alt keys, repeat suppression, invalid display and client codes, skipping closed slots, and modal and pointer precedence. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display --test keyboard`
- `cargo xtask test-desktop-sdk` checks package focus, state and closure on the regular console image. Captures end in `desktop-sdk-switch-demo.ppm` and `desktop-sdk-switch-restored.ppm`.
- `cargo xtask test-desktop-sdk PATH` optionally checks the original `sdk-window` package. `cargo xtask test-desktop` and `cargo xtask test-shell` exercise the graphical and console regressions.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 76 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The regular console guest restored SDK window 3, reported Demo window 1 activated, then reported window 3 activated on reverse Tab. Captures showed `d` in Demo and `COUNT 02` in the SDK window. The trace showed three client tasks for the entire switch sequence. Alt+F4 ran the SDK callback with counter 2 and closed the window. QEMU returned 0.
- The Desktop probe clicked X on an unresponsive window, confirmed the pending title, then used Alt+F4 to collect the task and reopen the freed slot. The probe returned its expected debug-exit status 59.
- On base `90e39d4`, `cargo xtask test-desktop` passed all nine guests and `cargo xtask test-shell` passed with QEMU status 59.
- The original SDK package (SHA-256 `3459cba3c1126e8e7236aae218f73867db3f695eba80497a1ebb968d93b3e470`) passed the switch sequence and its legacy immediate close with QEMU status 0.
- After rebasing onto Milestone 129 (`b44e749`), all 76 focused host tests and Clippy passed again. `cargo xtask test-desktop-sdk` repeated the shortcut path on the regular image and returned QEMU status 0, and `cargo xtask image` rebuilt `target/genesis/novaos.img`.
