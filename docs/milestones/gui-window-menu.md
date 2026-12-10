# Desktop acceptance — Window actions menu

[Window menu decision](../adr/gui-window-menu.md)

| Criterion | Verification |
| --- | --- |
| Open and use the actions from the keyboard. | QEMU opens the active SDK window's menu with Alt+Space, checks the highlighted row, navigates with Home and End, and minimizes the window with Enter. |
| Close a minimized window from the taskbar. | QEMU right-clicks the minimized package, checks the Restore and Close labels, and selects Close. The callback sees the preserved counter and the trace confirms closure while hidden. |
| Reuse window state and respect the input boundary. | Host tests cover geometry actions, cooperative and forced close of a hidden client, menu teardown when its window exits, PS/2 repeat handling, and exclusion from client navigation codes. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display --test keyboard`
- `cargo xtask test-desktop-sdk` checks both menu paths on the regular image. Captures end in `desktop-sdk-window-menu-keyboard.ppm` and `desktop-sdk-window-menu-taskbar.ppm`.
- `cargo xtask test-desktop` checks the earlier graphical workflows. `cargo xtask test-shell` covers text console input.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 79 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The regular console guest captured the selected keyboard row after Alt+Space, minimized SDK window 3 with Enter, and opened its taskbar menu with the right button. The capture verified Restore and Close. Desktop then closed the still-minimized window, the SDK callback observed counter 2, and QEMU returned 0.
- `cargo xtask test-desktop` passed all nine guests. Eight probe runs returned their expected QEMU status 59 and the regular SDK guest returned 0.
- The original SDK package passed the same menu path with immediate closure and QEMU status 0. `cargo xtask test-shell` returned its expected status 59, and `cargo xtask image` rebuilt `target/genesis/novaos.img`.
