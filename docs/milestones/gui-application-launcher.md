# Desktop acceptance — Application launcher

Open Apps in the taskbar to start a bundled application in a free window. [Launcher decision](../adr/gui-application-launcher.md)

| Criterion | Verification |
| --- | --- |
| Open a third window from the desktop. | QEMU opens Notes from Apps while Demo and the original Notes remain open. The third task has a separate surface and a blank note. Keys update the new note while the original retains its text. |
| Route menu input to the menu. | Host tests verify that an outside click dismisses the menu without starting a client gesture. QEMU dismisses with Escape and types into the original Notes window afterwards. |
| Preserve a minimized window. | QEMU checks that the third frame disappears on minimize and restores its typed text from the taskbar. |
| Handle capacity and reuse. | QEMU checks the disabled menu entries at capacity and verifies the unchanged task count. Closing the third window releases its grant, collects its task and removes its taskbar button. Launching Demo then uses the freed slot. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test display --test surface` checks window allocation, stacking, input and rendering.
- `cargo xtask test-desktop` exercises the launcher in QEMU. Serial output is in `target/genesis/serial-console-desktop-probe.desktop.serial`. The menu and window captures are in the adjacent `*.desktop-launcher-*.ppm` files.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` verify the wider build, runtime and image.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 38 pointer, display and surface tests passed. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The extra Notes window ran as child 4. Closing released its grant and four buffer pages. Demo reused the slot as child 5. The original note remained visible throughout. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0. All 235 host tests and 89 QEMU scenarios passed. Ordinary no-VGA boot verified four retired tasks and replies 42 and 118, with the CPU idle at CPL 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
