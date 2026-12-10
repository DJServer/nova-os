# Desktop acceptance — Client surface back buffers

[Back-buffer decision](../adr/gui-surface-back-buffer.md) · [Surface ABI](../specifications/ABI.md)

| Criterion | Verification |
| --- | --- |
| Keep accepting input while a frame awaits acknowledgement. | QEMU holds the first window's acknowledgement after painting `a`. The client reports completing separate paints for `ab` and `abc` before the hold ends. |
| Keep the published picture complete and publish the latest private frame. | A framebuffer capture during the hold still shows `a`. After release, the next frame shows `abc` and the guest reports no extra presentation. |
| Keep both surface formats and resize semantics. | Host tests check that the shared bytes stay intact while busy, then confirm that the next raster payload or command count and extent are copied together. The desktop suite includes resize, pointer, focus and recovery. |
| Preserve the existing native package contract. | In the regular console guest, launch the rebuilt standalone SDK example and the unchanged package from the prior SDK milestone in separate runs. Verify keyboard, pointer and window closure for each. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display`
- `cargo xtask test-desktop` includes the QEMU back-buffer probe and the rebuilt SDK example. The probe writes `*.desktop-back-buffer-{held,latest}.ppm` in `target/genesis`.
- `cargo xtask test-desktop-sdk PATH` tests the exact bytes of a package from an earlier version 6 SDK build.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests ran x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 60 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The back-buffer probe reported frame 3, both private paint markers, then frame 4 after the acknowledgement. Screen captures showed `a` during the hold and `abc` after release. The probe guest shut down with its expected QEMU debug-exit status 59.
- `cargo xtask test-desktop` passed all nine QEMU runs. Eight probe guests returned their expected status 59, and the regular console guest ran the freshly rebuilt SDK example and exited with status 0.
- A separate regular console run installed and launched the previous SDK milestone's unchanged `sdk-window` package (SHA-256 `3459cba3c1126e8e7236aae218f73867db3f695eba80497a1ebb968d93b3e470`). It accepted Space and a click on Add, collected the window task on close, and exited with QEMU status 0.
- `cargo xtask image` rebuilt the 16 MiB `target/genesis/novaos.img`.
