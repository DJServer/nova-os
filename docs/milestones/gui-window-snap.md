# Desktop acceptance — Window edge placement

[Window placement decision](../adr/gui-window-snap.md)

| Criterion | Verification |
| --- | --- |
| Preview placement until the operator releases the title. | In QEMU the left-half outline is visible before release and its interior still shows the floating desktop. The host tests check that leaving the strip or closing the window clears the preview damage. |
| Dock and move a live window between halves. | QEMU places Notes on the left and then right and checks the typed note in both positions. A host test verifies the split on an odd-width screen. |
| Return to floating geometry. | Pulling Notes from the right restores its former frame size at the pointer and clears the old tile. A host test verifies that the Restore button brings back the complete original rectangle. |
| Maximize at the top. | QEMU drags Notes to the upper edge and checks the full drawable extent, preserved text and visible taskbar. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display`
- `cargo xtask test-desktop` includes the placement scenario and the earlier Desktop and SDK scenarios. The guest serial log is `target/genesis/serial-console-desktop-probe.desktop.serial`. The framebuffer captures end in `desktop-snap-{preview,left,right,detached,top}.ppm`.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 66 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The placement probe showed a left-half outline before release. Notes rendered the same text in both 318×375 side placements, returned to 238×137 when pulled into the work area, then used 638×375 at the top edge. The capture preserved the taskbar, and QEMU shut down with its expected debug-exit status 59.
- `cargo xtask test-desktop` passed all nine guests both before and after rebasing onto Milestone 125 (`91989fe`). On the final base the eight probe guests returned their expected status 59, and the regular console guest verified the installed SDK example and returned 0. All 66 focused host tests and Clippy passed again on that base.
- `cargo xtask image` rebuilt the 16 MiB `target/genesis/novaos.img` on Milestone 125.
