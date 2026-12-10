# Desktop acceptance — Window widgets

Start the desktop with `run desktop` and open Files or Terminal from **Apps**. [Widget decision](../adr/gui-window-widgets.md)

| Criterion | Verification |
| --- | --- |
| Show the state of actionable controls. | QEMU captures New Folder hovered and pressed in Files. It checks the disabled create button on `/boot`. |
| Cancel an unintended activation. | QEMU presses New Folder, drags to New File and releases. Neither form opens and the directory list remains visible. Host tests also cover release on the armed control, losing focus and layout changes. |
| Place a filename caret where the user clicks. | QEMU clicks just before the extension during rename, checks the caret pixel and replaces the basename while preserving the extension. The renamed file and its contents still survive reboot. A host test covers horizontally scrolled input and clamping. |
| Use the same text primitives in Terminal. | QEMU clicks inside a command, moves one character with the keyboard and inserts the missing character. It checks the command and its output on the framebuffer. |

## Reproduce

- `cargo test --locked -p nova-tests --test widgets --test file_browser --test terminal --test surface`
- `cargo xtask test-files` and `cargo xtask test-desktop`. The Files test records widget captures with the `desktop-widgets` suffix under `target/genesis`.

## Observed results

2026-12-10, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 30 widget, file-browser, terminal and surface tests passed. |
| Focused Clippy | Exit 0 for the host ABI, tests and xtask and for the freestanding Desktop binary. |
| `cargo xtask test-files` | Exit 0. Both guests halted with exit 59. Framebuffer captures confirmed hover, press, drag-off cancellation and caret placement. The renamed file retained its data after reboot. |
| `cargo xtask test-desktop` | Exit 0 on retry. All seven guests halted with exit 59. The Terminal frame showed the clicked caret, and the subsequent keyboard edit and command output matched the expected text. Files, Settings and recovery passed in the same run. |

The first Terminal run produced `acbd` instead of `abcd` when the test issued Right immediately after the mouse release. The revised scenario waits for the frame and checks the caret before continuing with the keyboard.
