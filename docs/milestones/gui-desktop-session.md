# Desktop acceptance — Ordinary desktop session and taskbar clock

[Desktop session decision](../adr/gui-desktop-session.md)

| Criterion | Verification |
| --- | --- |
| Start the regular desktop with an empty workspace. | The regular QEMU guest reports no window frame and spawns no client before the operator launches one, and the capture shows the taskbar without task buttons. |
| Offer only real applications and pack the taskbar. | Host tests check that the session launcher omits the test client, opens Notes from the keyboard, and moves task buttons left when an earlier window closes. The prototype layout keeps its pinned buttons in place. |
| Show the UTC time on the taskbar. | Host tests check the `HH:MM UTC` text, damage only on change and invalid readings. The QEMU guest compares the clock pixels with the reported time, accepting the next minute. |
| Keep existing workflows working in a session. | The regular guest opens Notes from the keyboard launcher, installs and launches the SDK package as window 2, and runs the window shortcut and menu checks. |

## Reproduce

- `cargo test --locked -p nova-tests --test desktop_session --test surface --test desktop_apps --test notes --test terminal --test pointer --test display --test keyboard --test widgets --test file_browser`
- `cargo xtask test-desktop-sdk` checks the session on the regular image. Captures start with `desktop-session-empty.ppm`.
- `cargo xtask test-desktop` checks the probe image's earlier graphical workflows and the regular SDK guest.

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM at 1280×800.

- All 90 focused host tests passed, including 4 new session tests. `cargo xtask check` passed with Clippy.
- The regular guest reported `Desktop: clock 21:41 UTC` with no window frame or client spawn. The capture showed an empty workspace, the taskbar without task buttons and the reported time. Notes opened from the keyboard launcher as window 1 and the SDK package ran as window 2. Its shortcut, menu and cooperative close checks passed, and QEMU returned 0.
- `cargo xtask test-desktop` passed all nine probe guests with the prototype layout and status 59, and the regular SDK guest with status 0. The first run captured Installed Apps before its "No graphical window" status was painted: the server reported the ended package before painting it. The server now reports after the repaint, and the rerun passed.
- `cargo xtask test-shell` returned its expected status 59, and `cargo xtask image` rebuilt `target/genesis/novaos.img`.
