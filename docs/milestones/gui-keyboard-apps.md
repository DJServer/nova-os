# Desktop acceptance — Keyboard Apps launcher

[Keyboard input decision](../adr/gui-keyboard-apps.md) · [Window SDK](../WINDOW-SDK.md)

| Criterion | Verification |
| --- | --- |
| Start an installed application using the keyboard. | QEMU uses F10 and Up to focus Installed Apps, checks the highlight, enters the submenu and launches the out-of-tree SDK package with Enter. |
| Keep keyboard focus scoped to the menu. | QEMU enters a character and a navigation key while Apps is open, dismisses it with Escape, and confirms that only the next typed character reaches the original Notes row. |
| Keep paging and limits accessible. | Host tests cover wrapping, Home and End, Back and More, skipping disabled launches and handing selection back to pointer input. |
| Keep the display and client key protocols separate. | Host tests check F10 make, repeat and release, display navigation code 8 and its rejection by the surface decoder. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test desktop_apps --test notes --test terminal --test pointer --test display --test keyboard`
- `cargo xtask test-desktop-sdk` runs the keyboard scenario on the normal console image. Captures end in `desktop-sdk-keyboard-menu.ppm` and `desktop-sdk-menu-dismissed.ppm`.
- `cargo xtask test-desktop` includes both launcher input paths. `cargo xtask test-shell` exercises the console and shell regressions.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 73 focused host tests passed. Clippy passed for the affected host crates and the freestanding Desktop and Notes binaries.
- The regular console guest ignored F10 at the boot prompt. In Desktop it dismissed Apps and rendered only `t` in the original Notes row. It then showed the keyboard highlight on Installed Apps and launched the SDK package without a pointer action. The guest accepted inputs inside the new window, closed it cleanly and returned QEMU status 0.
- `cargo xtask test-desktop` passed all nine guests, including keyboard and mouse launches, window capacity and focus. Eight probe guests returned their expected QEMU status 59, and the regular console guest returned 0.
- `cargo xtask test-shell` passed on a separate console guest (QEMU status 59). `cargo xtask image` rebuilt the 16 MiB `target/genesis/novaos.img`.

The first SDK run reached the Desktop and faulted at the guard below its one-page user stack during F10. Keyboard selection now enumerates actions independently of pointer hit testing and repaints only the launcher panel when the highlighted action changes.
