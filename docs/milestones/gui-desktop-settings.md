# Desktop acceptance — Settings

Open the desktop with `run desktop` and click **Settings** on the right of the taskbar. Click **1 Default** or **2 Contrast**, or press the corresponding number while the panel is open. The footer shows the load or save state. [Appearance decision](../adr/gui-desktop-settings.md)

| Criterion | Verification |
| --- | --- |
| Apply a visible theme through the actual desktop. | QEMU clicks Contrast and checks the black desktop, yellow focused title and Saved to disk label. A host input test confirms the panel retains client focus. |
| Restore the preference before the first desktop paint. | QEMU boots a second guest with the same writable disk. The contrast pixels are present before opening Settings. Selecting Default with the keyboard saves it back to the same volume. |
| Keep the desktop usable without writable storage. | A third guest has no data disk. The keyboard changes the theme and QEMU verifies the Session only label and contrast pixels. |
| Enforce display ownership and preserve the durable record. | A built-in demo client probes both calls and receives denied. Host tests cover an empty entry, an unsupported record and an interrupted VFS update followed by retry. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test data_vfs`
- `cargo xtask test-settings` runs the three guests and saves serial traces and display captures with the `desktop-settings` suffixes under `target/genesis`. The scenarios also run in `cargo xtask test-desktop` and `cargo xtask test`.

## Observed results

2026-12-10, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. All three guests used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 24 pointer and data VFS tests passed. |
| `cargo xtask test-settings` | Exit 0. All three guests halted with exit 59. The console reported Contrast saved to disk, Contrast restored at startup, Default saved by keyboard and Contrast session only on the diskless guest. The framebuffer checks confirmed both palettes and the save status. Each guest's demo client reported that both operations were denied. |
| `cargo xtask check` | Exit 0. Formatting, Clippy and the freestanding check matrix passed. |
| `cargo xtask test-desktop` | Exit 0. Standalone desktop, window controls, launcher, Notes, Terminal, Files and Settings passed. |
| `RUST_TEST_THREADS=1 cargo xtask test` | Exit 0 on `1340cdd`. All 257 host tests and 94 QEMU scenarios passed, including the ordinary no-VGA boot. That boot retired four tasks, returned replies 42 and 118, and reached `CPL=0 HLT=1 IF=0`. |
| `cargo xtask image` | Exit 0. Built the 16 MiB `target/genesis/novaos.img`. |

An initial full run stopped on a temporary disk lock in the host VFS import test. With host tests serialized via `RUST_TEST_THREADS=1`, the import passed. The first retry reached the desktop scenario and exposed an outdated exact serial expectation. The standalone desktop acceptance test now expects the startup appearance entry explicitly.

The corrected run reached the repository tests, which require local listeners at `127.0.0.1`. The final successful run allowed those listeners.
