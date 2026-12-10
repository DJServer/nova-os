# Desktop acceptance — Client window options

[Window options decision](../adr/gui-window-options.md) · [Window SDK](../WINDOW-SDK.md)

| Criterion | Verification |
| --- | --- |
| Open a package window using the client's options. | QEMU runs the out-of-tree SDK example from Apps, receives a 260×116 drawable frame and reads `SDK Counter` on the title bar. The taskbar shows the registered package name. |
| Keep geometry under operator control. | QEMU maximizes the SDK window and checks the updated frame and counter value. Host tests check work-area clamping and geometry already chosen by the user. |
| Bound and validate the opening values. | Host tests verify the wire representation, reject malformed extent and title values independently and confirm that older clients' zero-initialized metadata keeps launcher defaults. |
| Keep earlier packages working. | QEMU opens the previous SDK package from Apps and verifies its original title, keyboard and pointer input, and closure. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display`
- `cargo xtask test-desktop-sdk` rebuilds an external project and checks opening, input, maximization and closure on the regular console image. The capture names are `*.desktop-sdk-window.ppm` and `*.desktop-sdk-maximized.ppm` under `target/genesis`.
- `cargo xtask test-desktop-sdk PATH` tests the exact bytes of an earlier `sdk-window` package.
- `cargo xtask test-desktop` includes the SDK scenario and previous GUI regressions.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 64 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The regular console guest received a 260×116 frame from the newly built SDK package. The capture showed `SDK Counter` in the window chrome and the `sdk-` prefix of the registered package in the taskbar. Maximizing gave the app 638×375 logical pixels and kept the counter at 2. The close callback received 2, Desktop collected the task, and QEMU exited 0.
- All nine runs in `cargo xtask test-desktop` passed. Eight probe guests returned their expected QEMU debug-exit status 59, and the regular console guest returned 0.
- The original SDK milestone's unchanged package (SHA-256 `3459cba3c1126e8e7236aae218f73867db3f695eba80497a1ebb968d93b3e470`) retained its default title and immediate close path. Its separate regular console guest exited 0.
- An external package generated from the preceding cooperative-close revision `4b8898c` (SHA-256 `2a9347523f419a39f66ad12c6c6b7da6881d84f54d6bab8c91aa8601e134c905`) retained its default title and ran its close callback. Its separate regular console guest also exited 0.
- `cargo xtask image` rebuilt the 16 MiB `target/genesis/novaos.img`.
