# Kernel acceptance — Larger VFS transfers

[VFS transfer decision](../adr/kernel-vfs-transfer.md)

| Criterion | Verification |
| --- | --- |
| One call moves 16 KiB. | In the probe image Files writes 16384 bytes to `/data/transfer-probe` in one call, reads them back in one call, compares them and removes the file. |
| Longer calls are refused. | A read of 16385 bytes into Files' heap returns status 12. The following read then starts at offset zero. |
| Small programs are unchanged. | `nova-fs` and `nova-domains` keep their 256- and 512-byte pieces. The full `cargo xtask test` keeps the file, quota and isolation scenarios unchanged. |
| The editor and preview still work. | `cargo xtask test-files` passes its editor, preview and persistence checks. |

## Reproduce

- `cargo xtask test-files` reports `Files: 16384 bytes written and read in one call each; a longer read refused.`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 309 host tests passed.
- `cargo xtask test-files` passed and printed `Files: 16384 bytes written and read in one call each; a longer read refused.`
- The full `cargo xtask test` exited 0 in 867 s with 598 verification lines.
