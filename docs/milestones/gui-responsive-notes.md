# Desktop acceptance — Responsive Notes

[Resizable surface decision](../adr/gui-responsive-surfaces.md)

| Criterion | Verification |
| --- | --- |
| Reflow when a window narrows. | The QEMU scenario types in Notes, narrows the frame and checks text on a wrapped row and the caret on the third visible row. The host test checks exact wrapped fragments, short-height scrolling and the retained insertion offset. |
| Keep drawing and input aligned. | QEMU clicks and inserts on a wrapped row, then expands and maximizes. The maximized app uses the full body and accepts a click past the old raster width. The insertion and caret survive restoring the frame. |
| Keep instances independent. | QEMU opens a second Notes window and checks its text and original position after resizing and restoring the first. |
| Preserve the surface budget and existing client path. | Frame protocol tests check the 4-page budget, version, bounds and rejection of unexpected geometry or excess commands. The desktop QEMU suite also exercises the Demo raster, the standalone desktop, and client faults and restarts. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test display --test surface --test notes`
- `cargo xtask test-desktop` records serial output in `target/genesis/serial-console-desktop-probe.desktop.serial` and captures narrower, edited, maximized and restored views in `*.desktop-notes-reflow-*.ppm`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration and image creation.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 50 pointer, display, surface and Notes tests passed. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The Notes viewport reached 30×66 when narrowed, 638×375 when maximized and 238×137 after restoring. Serial output confirmed the wrapped-row click at 10,27 and the maximized click at 160,27. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0. All 240 host tests and 89 QEMU scenarios passed. The ordinary no-VGA boot retired four tasks, returned replies 42 and 118, and left the CPU idle at CPL 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
