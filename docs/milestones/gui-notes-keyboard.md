# Desktop acceptance — Notes keyboard controls

Built on `main` at `cc509fd30729e027fb8b18f0aa2d3166c1559101`. [Desktop keyboard decision](../adr/gui-notes-keyboard.md)

| Criterion | Evidence |
| --- | --- |
| Distinguish navigation from text and key releases. | Host tests cover all seven extended make and break sequences, display and surface encodings, reserved bits and older protocol versions. |
| Move and edit both rows with the keyboard. | Notes model tests cover row edges, clamping, crossings and Delete versus Backspace. QEMU changes `hix` and `ok` to `hiyx` and `xk` with keyboard input and verifies the caret at the end of the shorter row. |
| Preserve console input and desktop behavior. | The keyboard guest edits `version` with both Backspace and Delete and retains End scrollback navigation. The desktop guest repeats pointer drag, hover, focus, resize, editing and restart. |

## Reproduce

- `cargo test --locked -p nova-tests --test keyboard --test display --test surface --test notes` checks decoding, protocol and caret behavior.
- `cargo xtask test-desktop` drives the keys through QEMU. The capture is `target/genesis/serial-console-desktop-probe.desktop-notes-keyboard.ppm`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration, including the boot-console keyboard guest.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 39 keyboard, display, surface and Notes tests passed. |
| `cargo xtask test-desktop` | Exit 0. The capture matched both edited rows and the caret. QEMU exited 59 after `halt`. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| Console keyboard guest | QEMU exit 59. Both Backspace and Delete erased one character before the `version` command ran. End restored the live scrollback view. |
| `cargo xtask test` | Exit 0. All 231 host tests and 89 QEMU scenarios passed, including the 256-vCPU probe and ordinary boot with replies 42 and 118. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The same two fixed ASCII rows support both pointer and keyboard placement. The existing display grant protects keyboard access. The desktop ships matching version 4 clients and server. Validation is in QEMU.
