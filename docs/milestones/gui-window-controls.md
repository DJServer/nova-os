# Desktop acceptance — Window controls

The desktop starts with its test client and Notes. Both remain independently controllable through the pointer. [Window controls decision](../adr/gui-window-controls.md)

| Criterion | Verification |
| --- | --- |
| Move and resize a visible window. | The existing QEMU drag and resize scenarios verify frame position, size, repaint and client state. Host tests also check dragging a maximized title back to normal size. |
| Minimize and restore a running client. | QEMU checks that minimized Notes disappears, Window 1 receives the next key and Notes shows its earlier text when restored from the taskbar. Host tests verify behavior when all windows are hidden, including ignoring keys. |
| Maximize and return to the previous frame. | QEMU samples the enlarged title and body, taskbar and note. It then checks the previous title position and exposed desktop. Host tests also restore a minimized maximized window. |
| Close and relaunch an application. | QEMU checks that an off-button release cancels close, and then verifies cancellation, grant release, collection and buffer destruction for the selected client. Relaunch starts a fresh Notes process with a blank note. The scenario also closes a previously faulted client. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test display --test surface` covers the desktop model, rendering and surface protocol.
- `cargo xtask test-desktop` drives the pointer and keyboard in QEMU. The serial log is `target/genesis/serial-console-desktop-probe.desktop.serial`. The window states are captured in the adjacent `*.desktop-window-{minimized,restored,maximized,closed,reopened}.ppm` files.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration and image creation.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 36 pointer, display and surface tests passed. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The desktop released the Notes grant, collected child 3 and destroyed four buffer pages. Relaunch started `notes.elf` as child 4, and the reopened note was blank. Closing Window 1 after its client faulted also collected its task record. |
| `cargo xtask test` | Exit 0. All 233 host tests and 89 QEMU scenarios passed. Ordinary no-VGA boot verified four retired tasks and replies 42 and 118, with the CPU idle at CPL 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
