# Desktop acceptance — Delete in Files

[Files delete decision](../adr/gui-files-delete.md)

| Criterion | Verification |
| --- | --- |
| Confirmed removal. | In `/data/work` the probe guest creates `old.txt` and presses the Delete button once. The footer must ask for a second press and the entry must remain. One press of the Delete key then removes it and selects `new.txt`. |
| Folders must be empty. | The guest creates `keep/inner.txt`, presses Delete twice on `keep` and must see `Folder is not empty`. |
| Durable result. | After a reboot the folder shows `keep` and `new.txt`. The host reads the volume and requires no `work/old.txt` and an intact `work/keep/inner.txt`. |

## Reproduce

- `cargo xtask test-files`. Captures include `desktop-files-delete-armed.ppm`, `desktop-files-deleted.ppm` and `desktop-files-delete-refused.ppm`.

## Observed results

2026-12-11, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM at 1280×800.

- `cargo xtask test-files` passed: the armed footer, removal by key, the non-empty refusal, the reboot listing and the volume check.
- The full `cargo xtask test-desktop` passed all nine probe guests and the regular guest. `cargo xtask check` passed with Clippy, all 302 host tests passed, `cargo xtask test-shell` returned its expected status 59 and `cargo xtask image` rebuilt the image.
