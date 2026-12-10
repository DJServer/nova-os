# Desktop acceptance — Boot into the desktop

[Desktop boot decision](../adr/gui-desktop-boot.md)

| Criterion | Verification |
| --- | --- |
| The option is parsed strictly. | Host tests accept `desktop` among other words and reject the empty line, `desktops`, `no-desktop`, `desk top` and `DESKTOP`. |
| The session starts without input. | `cargo xtask test-desktop-boot` boots `serial-console-desktop-boot.img` and types nothing. The serial log must report `Boot option desktop. Starting desktop.` and the session clock before any `nova>` prompt, and no window may open. |
| The prompt remains reachable. | The guest presses F10, End and Enter. Desktop must report `Desktop: exit to console`, `nova>` must follow, and `halt` must stop the guest. |
| Other images are unchanged. | The full `cargo xtask test` boots the ordinary and probe images to their prompts. |

## Reproduce

- `cargo test --locked -p nova-tests --test boot_options`
- `cargo xtask test-desktop-boot`, which `cargo xtask test-desktop` also runs.
- `cargo xtask desktop` opens the same image in a QEMU window.

## Observed results

2026-12-11, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM at 1280×800.

- All 319 host tests passed, including the 2 boot option tests. `cargo xtask check` passed with Clippy.
- `cargo xtask test-desktop-boot` passed. The serial log showed `Boot option desktop. Starting desktop.` and `Desktop: clock 23:10 UTC` with no prompt before them. F10, End and Enter returned to `nova>`, and `halt` stopped the guest.
- The full `cargo xtask test` ran for 882 s. Every desktop, Files, session and boot scenario passed, along with all earlier suites. The non-writable `test_repository_dependencies` guest then failed once: its repository client reported `secure entropy or guest UTC clock unavailable`. This slice does not touch that path. Two reruns of the writable variant passed. A separate run of the steps that the failure skipped also passed: the non-writable variant, storage acceptance and the ordinary boot check. The intermittent platform error remains open.
