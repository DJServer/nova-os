# Desktop acceptance — Resizable windows

Desktop branch based on `main` at `b792303b510f25f3215fc1564499f26553981c9a` (Milestone 110). The last desktop milestone in that baseline is 092. [Desktop resize decision](../adr/gui-window-resize.md)

| Criterion | Evidence |
| --- | --- |
| Resize a window on screen. | Drag its lower-right grip to shrink and grow it. Pointer tests cover focus, overlapping windows, minimum and maximum dimensions, the release packet and a fixed upper-left corner. |
| Preserve the live client across a resize. | QEMU captures show the notes label clipped to a 72×50 window, its resize grip and the repainted area around it. Restoring 480×300 reveals the previous note and focus again. |
| Keep resize input in the compositor. | The existing client phase continues to report only its two surface presses and releases. The new grip drags do not add surface events. |
| Return from a window application started without a desktop. | Running `notes.elf` in the ordinary shell returns status 3 and the shell prompt. Under the desktop it still draws its first frame and accepts input. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test display --test surface` covers the desktop model, rendering and surface protocol.
- `cargo xtask test-desktop` checks the keyboard and pointer in QEMU. The serial log is `target/genesis/serial-console-desktop-probe.desktop.serial`. Captures are `target/genesis/serial-console-desktop-probe.desktop-small-window.ppm` and `target/genesis/serial-console-desktop-probe.desktop-restored-window.ppm`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration.

## Observed results

2026-12-08, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 29 pointer, display and surface tests passed, including two new resize tests. |
| `cargo xtask test-desktop` | Exit 0. QEMU exited 59 after `halt`. The notes window reported 72×50 and 480×300, both captures matched, and the direct shell launch of `notes.elf` returned status 3. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0. All 215 host tests and 87 QEMU scenarios passed. The run included the desktop, AP IPC on 4, 8, 16 and 256 vCPUs, and ordinary no-VGA boot with replies 42 and 118. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The compositor resizes its frame and clips an existing client image. Client buffers retain their fixed dimensions and pixel scale. Dynamic client layout and resizable buffers are separate GUI work. The 0.2.0 tenant-isolation gates remain in the [server roadmap](../ROADMAP-TENANT-ISOLATION.md).
