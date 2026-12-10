# Desktop acceptance — Files

Open **Apps → Files** while running the desktop from the boot console. [Files decision](../adr/gui-file-manager.md)

| Criterion | Verification |
| --- | --- |
| Browse the real VFS. | QEMU opens the mounted `/data`, selects an entry, opens a directory and previews the two known lines in the fixture file. It checks the disabled create control on `/boot`. |
| Create and rename through the window. | QEMU creates `work` and `work/new.txt`, then renames `readme.txt` to `guide.txt`. An attempted duplicate create shows the collision error. The preview still shows the original bytes. |
| Enforce the metadata grant. | The QEMU probe checks denial of write-open, removal and cross-directory rename using absent paths on the test volume. |
| Persist operations across a reboot. | A second guest mounts the same volume. QEMU checks the renamed file and new directory entry in the window. The host verifies the old name is gone, the new file is empty and the renamed file retains its bytes. |
| Keep navigation usable after resize. | Host tests cover toolbar wrapping, row hit testing, selection scrolling and strict filename composition. |

## Reproduce

- `cargo test --locked -p nova-tests --test file_browser --test pointer --test terminal --test surface`
- `cargo xtask test-files` runs the two focused guests. It writes `target/genesis/serial-console-desktop-probe.desktop-files.serial`, a second log with the suffix `.desktop-files-reboot.serial`, and the related `*.desktop-files-*.ppm` captures. `cargo xtask test-desktop` also includes both guests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration and image building.

## Observed results

2026-12-09, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. Both desktop guests used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 40 file-browser, pointer, terminal and surface tests passed. |
| `cargo xtask test-files` | Exit 0. Both guests exited 59 after `halt`. The VFS denied write-open, removal and cross-directory rename. The recreated view showed `guide.txt`, `work` and `work/new.txt`. The host verified the old name was absent and the renamed file retained both original lines. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0. All 249 host tests and 91 QEMU scenarios passed. The ordinary no-VGA boot retired four tasks, returned replies 42 and 118, and left the CPU idle at CPL 0. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

Early runs exposed a guest startup stack overflow in the probe image and cursor overlap in one screenshot assertion. Separate mode stack frames and pointer placement corrected those failures. Two intermediate guests received SIGTERM before completing their scenarios. The focused files test now uses its own short-lived guests.

### Milestone 122 integration

2026-12-10, Files commit `72397f1` on Milestone 122 (`aff68dc`), with Desktop Files operation 73.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. Formatting, Clippy and the freestanding check matrix passed. |
| `cargo xtask test-files` | Exit 0. Both QEMU guests exited 59. The denial checks and the persisted file names and bytes satisfied the criteria above. |
| `cargo xtask test` | Exit 0. All 254 host tests and 91 QEMU scenarios passed, including Files after reboot and the ordinary no-VGA boot. The boot retired four tasks, returned replies 42 and 118, and reached `CPL=0 HLT=1 IF=0`. |
| `cargo xtask image` | Exit 0. Built the 16 MiB `target/genesis/novaos.img`. |
