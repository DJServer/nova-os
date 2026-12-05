# Milestone 084 — Pointer input and desktop prototype acceptance

Built on `main` at `01eb436a9417a099c4a780daab7a91e47b2db588`. [ADR 0084](../adr/0084-pointer-desktop-prototype.md) defines the pointer input, the desktop model, the renderer and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The PS/2 mouse works beside the keyboard. | The guest acknowledges the mouse commands on the auxiliary port. Mouse movement and clicks at the console prompt do not stop the keyboard from typing `desktop`. |
| Packets decode to screen movement. | Each reported press position equals the layout's starting cursor plus the `mouse_move` steps the harness sent, with Y downward. The desktop closes with zero discarded pointer bytes. Host tests cover signs, buttons, resynchronization after stray bytes and dropped overflow packets. |
| A title bar drags its window. | The press on the second window's title bar is followed by `window 2 moved to` the corner the harness expects. The capture shows the title bar over the first window and the vacated area repainted with the desktop color. |
| A press raises and focuses a window. | The press on the first window's uncovered body reports `focus window 1`. The capture shows the first window's body over the overlap and the focused and unfocused title colors swapped. |
| Typed text reaches the focused window. | Keyboard bytes produce `window 2 text "n"` through `"nova"` and the text is drawn in the window. Host tests cover Backspace, control bytes and the 24-byte limit. |
| Every report describes the screen. | Reports appear only for presses, releases and typed bytes, in the expected order, each after the damaged area is painted. |
| The console returns. | Escape closes the desktop. The console reports the packet count and repaints its background and history. |
| Preserve earlier behavior. | The keyboard and scrollback guest, the console acceptance guest and every other scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test pointer --test keyboard` runs the host tests.
- `cargo xtask test-desktop` runs the pointer guest. Captures are in `target/genesis/serial-console-probe.desktop-{dragged,raised,console}.ppm`, and the serial log is in `target/genesis/serial-console-probe.desktop.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test pointer --test keyboard` | Exit 0. Seven pointer and desktop tests and three keyboard tests passed. |
| `cargo xtask test-desktop`, alone and within `cargo xtask test` on the final code | Exit 0 both times, and QEMU exited 59 after `halt`. The 1280x800 screen opened with the cursor at 640,400, the first window at 128,133, the second at 512,240, each 480x300 with a 24-pixel title bar. The guest reported `press at 542,252 on window 2 title`, `release at 398,295; window 2 moved to 368,283`, the text `"nova"`, `press at 248,358 on window 1 body; focus window 1` and `Desktop closed: 13 pointer packets, 0 discarded.` A first draft also reported text after every cursor movement; the harness now rejects any extra report. |
| `cargo xtask test` | Exit 0. All 141 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without the Y inversion, the host tests failed and the guest's first press landed elsewhere. Without raising a pressed window, the host tests failed and the guest did not report `focus window 1`. Without the damage of a moved window, the host tests failed and the capture still showed the window's old body at 984,532. With the console decoding mouse bytes as keys, the clicks at the prompt garbled the typed command and the desktop never opened. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The prototype runs in the kernel at the boot prompt, polls with interrupts masked and draws into the front buffer. It supports the three-byte PS/2 packet and the left button only. The user-space display server, surfaces in shared buffers, double buffering, input routing by capability, IRQ-driven input, USB HID and wheel mice remain open. The reference PC has not run the prototype.
