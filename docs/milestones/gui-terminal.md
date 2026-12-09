# Desktop acceptance — Graphical Terminal

Open **Apps → Terminal** while running the desktop from the boot console. [Terminal decision](../adr/gui-terminal.md)

| Criterion | Verification |
| --- | --- |
| Start an independent terminal window from the launcher. | QEMU selects Terminal as the third window and sees its first presentation. |
| Edit and run a command in the window. | QEMU types an incomplete `echo`, uses Left to place the caret and repairs the argument before submitting. The capture verifies the edited command and its output glyphs. |
| Read the mounted VFS. | QEMU attaches a populated Virtio volume, runs `cd /data`, `pwd`, `ls` and `cat readme.txt`, and compares the displayed text to the fixture. It shrinks the window and scrolls back to the directory entry. |
| Keep focus and process lifetime scoped to the window. | QEMU sends a key to Notes while Terminal is minimized, restores Terminal with its transcript and closes only the terminal task. |
| Bound input, history and drawing. | Host tests cover insertion and deletion, path resolution, transcript reflow and eviction, and text-command clipping. |

## Reproduce

- `cargo test --locked -p nova-tests --test terminal --test surface --test notes --test pointer --test display`
- `cargo xtask test-desktop` produces serial evidence in `target/genesis/serial-console-desktop-probe.desktop.serial` and terminal captures in `*.desktop-terminal-{edit,files,scrollback,restored}.ppm`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration and image building.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 55 terminal, surface, Notes, pointer and display tests passed. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The capture showed the edited `echo abcd` command and the mounted file's two lines. At 238×47 logical pixels, Up scrolled back to `readme.txt`. Restoring retained the transcript, and closing collected child 4 and released its four-page surface. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0 on a fresh run. All 245 host tests and 89 QEMU scenarios passed. Ordinary no-VGA boot retired four tasks, returned replies 42 and 118, and left the CPU idle at CPL 0. The first invocation received SIGTERM during a UEFI start and ended before that probe reached the kernel. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
