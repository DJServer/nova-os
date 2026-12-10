# Desktop acceptance — Window SDK

Use the [Window SDK guide](../WINDOW-SDK.md) to build and stage the example. [SDK decision](../adr/gui-window-sdk.md)

| Criterion | Verification |
| --- | --- |
| Build a standalone project outside NovaOS. | The generated workspace resolves and builds with its own lockfile. The package inspector validates the native ELF and registered name `sdk-window`. |
| Reject an incompatible package ABI. | On the regular console image, the QEMU guest refuses to install a copy advertising ABI 2. It then installs the compatible package. |
| Launch the external binary from Apps. | The guest selects the installed package, reports a disk child and presents the counter window. |
| Route input to the window. | Framebuffer checks observe `COUNT 00` on launch, `COUNT 01` after Space and `COUNT 02` after the Add button. Closing the window collects the child. |

## Observed results

2026-12-10, macOS arm64, Rust 1.100.1, QEMU 11.1.4 (x86-64 Q35, UEFI, TCG, 128 MiB).

- The example built with `cargo build --release --locked --offline` in a standalone directory. The package inspector reported `sdk-window` 1.0.0 with a 21,112-byte executable. The tested `.npkg` SHA-256 was `3459cba3c1126e8e7236aae218f73867db3f695eba80497a1ebb968d93b3e470`.
- All 25 package, surface and desktop Apps host tests passed. Clippy passed with warnings treated as errors for `xtask`, `nova-abi`, `nova-tests` and the standalone release example.
- The regular console image rejected the ABI 2 copy, installed the tested `.npkg`, launched its window from Apps and rendered all three expected counter values. Closing the window collected the child, and QEMU exited with status 0 after guest shutdown.
- `cargo xtask test-desktop` passed all nine QEMU runs. The eight probe guests returned their expected debug-exit status 59, and the regular console guest passed the SDK scenario with a freshly generated example and exited with status 0.
- `cargo xtask image` built `target/genesis/novaos.img` (16 MiB).

## Reproduce

- `cargo test --locked -p nova-tests --test package --test surface --test desktop_apps`
- `cargo xtask test-desktop-sdk` builds in an independent temporary workspace. An optional example package path tests those exact bytes.
- `cargo xtask test-desktop` includes the SDK scenario. The serial trace and captures use the `desktop-sdk` name under `target/genesis`.
