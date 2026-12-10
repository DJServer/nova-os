# Desktop acceptance — Escape for windows and Exit to Console

[Session exit decision](../adr/gui-session-exit.md)

| Criterion | Verification |
| --- | --- |
| Escape does not end a session. | The regular QEMU guest presses Escape while Notes has focus and requires that Desktop keeps running. |
| Leave through Apps. | Host tests select Exit to Console with End and Enter and with a click, keep it reachable when every window is in use, and find no such row in the prototype layout. The regular guest leaves with F10, End and Enter and returns to the boot prompt. |
| Escape has a meaning in Files. | The regular guest opens Files from the keyboard, previews `/data/system/registry` and returns to `/data/system` with Escape. |

## Reproduce

- `cargo test --locked -p nova-tests --test desktop_session`
- `cargo xtask test-desktop-sdk`. Captures include `desktop-session-files-preview.ppm` and `desktop-session-files-escape.ppm`.
- `cargo xtask test-desktop` keeps the probe image's Escape exits.

## Observed results

2026-12-11, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM at 1280×800.

- All 302 host tests passed, including 2 new exit tests. `cargo xtask check` passed with Clippy.
- The regular guest pressed Escape in Notes and Desktop kept running. Files previewed `/data/system/registry` and returned to `/data/system` on Escape. F10, End and Enter reported `Desktop: exit to console`, the prompt returned and QEMU returned 0.
- The first `cargo xtask test-desktop` runs found two stack overflows on the one-page user stack: the Files client faulted at `0x402ff8` when it saved a new name, and the server faulted in `Desktop::launcher_row` when launching an installed package. After the fixes, `cargo xtask test-files` passed and the full `cargo xtask test-desktop` passed all nine probe guests and the regular guest.
- `cargo xtask test-shell` returned its expected status 59, and `cargo xtask image` rebuilt `target/genesis/novaos.img`.
