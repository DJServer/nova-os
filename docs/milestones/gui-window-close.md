# Desktop acceptance — Cooperative window close

[Window close decision](../adr/gui-window-close.md) · [Window SDK](../WINDOW-SDK.md)

| Criterion | Verification |
| --- | --- |
| Let opted-in applications finish work. | The rebuilt external SDK example starts from Apps. QEMU enters input to bring the counter to 2, clicks **X** and observes the SDK cleanup callback, exit status 0, task collection and window removal. |
| Keep the operator in control. | A QEMU fixture opts in and ignores the request. The first click displays the pending title and keeps the task alive. The second click cancels the task. The pinned shortcut can reopen the cleared slot. |
| Preserve existing apps and frame delivery. | The unchanged SDK package from the previous milestone starts and closes immediately. Host tests cover negotiation with older peers, a full input ring, a frame awaiting acknowledgement and clearing close state when a slot is reused. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display`
- `cargo xtask test-desktop-sdk` builds the counter outside the checkout and checks the callback and exit from a regular console guest.
- `cargo xtask test-desktop` also verifies the force-close path. The pending-title capture is `target/genesis/serial-console-desktop-probe.desktop-close-pending.ppm`.
- `cargo xtask test-desktop-sdk PATH` accepts the `sdk-window` package built before this milestone and verifies immediate closure through the same Apps path.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 62 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- `cargo xtask test-desktop-sdk` rebuilt an out-of-tree package and passed on the regular console image. Clicking **X** reported window 3 closing, the callback saw counter 2, task 4 exited with status 0, and Desktop collected the task and released its buffer before reporting the window closed. QEMU exited 0.
- The force-close probe captured **Closing - click X to force** after the first click while task 2 was still live. The second click collected task 2 and released its buffer. Reopening the pinned window started task 4 in the cleared slot. The probe guest returned its expected debug-exit status 59.
- All nine `cargo xtask test-desktop` runs passed. Eight probe guests returned their expected status 59. The regular console guest verified the freshly rebuilt package and exited 0.
- The previous SDK package (SHA-256 `3459cba3c1126e8e7236aae218f73867db3f695eba80497a1ebb968d93b3e470`) installed, opened from Apps, drew the counter and closed immediately by the legacy path. QEMU exited 0 on the separate run.
- `cargo xtask image` rebuilt the 16 MiB `target/genesis/novaos.img`.
