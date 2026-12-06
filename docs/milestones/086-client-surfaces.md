# Milestone 086 — Client surfaces in shared buffers acceptance

Built on `main` at `1807c926971c37eaaf5cb2b882daf9a1e84dffcd`. [ADR 0086](../adr/0086-client-surfaces.md) defines the desktop program, the surface layout and protocol, the server and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Clients draw into surfaces in shared buffers. | `run desktop` starts `desktop.elf`, a 29 KiB Rust program. It creates two four-page buffers, spawns `client 1` and `client 2` from its own image and grants each its buffer read-write. Each client draws its label into its surface. |
| The server composites presented frames. | Both clients report frame 1. The capture shows the blue and the red surface in the bodies of windows 1 and 2, scaled twice, with their labels in their own text colors. |
| Presentation waits for the server. | A client draws again only after the server acknowledges its frame. Without the acknowledgement, the second client never presents frame 2. |
| Keys reach only the focused client. | `h` and `i` arrive as frames 2 and 3 of window 2, and the capture shows `hi` in the second surface and no text in the first. Sending keys to the other client loses frame 2. |
| A client fault leaves the desktop running. | `!` faults client 1 with an invalid opcode. The kernel prints `Buffer release: id=2` and `Task child: id=2 faulted`. The server still raises window 2, and `x` arrives there as frame 4. The capture keeps client 1's last frame and shows `hix`. |
| Rights stay with the server. | Clients are denied the display and input, and the server may spawn only argument children of its own image. Without the desktop program's spawn right, the server never opens. With read-only grants, the clients fault before frame 1. |
| Exit cleans up. | Escape ends the server with status 0. Retirement destroys both buffers, releases the display and cancels the remaining client, and the console prints `Desktop closed.`. |
| The protocol and the renderer are host-tested. | Host tests cover the buffer size check, the presentation handshake and frame wrap, key order, a full ring and counter wrap, canvas clipping, the surface in its window body, merged runs and clipping to small windows. |
| Preserve earlier behavior. | The ADR 0085 phase of the desktop guest and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test display` runs the host tests.
- `cargo xtask test-desktop` runs both desktop phases. Captures of the client phase are in `target/genesis/serial-console-desktop-probe.desktop-{clients,isolated}.ppm`, and the serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo xtask console --display`, then `run desktop`, opens the desktop with clients interactively.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test surface --test display` | Exit 0. Six surface tests and five display tests passed. |
| `cargo xtask test-desktop`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. The client phase printed `Display attach: task=1 address=0x8000000000 1280x800`, two `Buffer create` lines with four pages, `Task spawn: id=2` and `id=3`, two `rights=rw` grants and the reports `window 1 frame 1`, `window 2 frame 1`, `window 2 frame 2` and `window 2 frame 3`. After `User FAULT: task=2 vector=6` and `Buffer release: id=2 address=0x414000` it printed `window 2 frame 4`, `Desktop closed: 23 pointer packets.`, both `Buffer destroy` lines, `Display release: task=1`, `Task cancel: id=3` and `Desktop closed.`. |
| `cargo xtask test` | Exit 0. All 152 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without the server's acknowledgement, and with keys sent to the unfocused client, the guest never reported `window 2 frame 2`. Without the desktop program's spawn right, the server printed `Desktop clients unavailable: spawn failed.` and exited with status 1, so the client desktop never opened. Without its buffer right, the server fell back to the standalone mode of Milestone 085 and no `window 1 frame 1` appeared. With read-only grants, the clients faulted and no `window 1 frame 1` appeared. With `render_with` ignoring surfaces, two host tests failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The server starts a fixed pair of clients from its own image, each with one fixed 96 by 40 surface. The protocol has no version and no window creation, resizing or closing requests. Applications from the package store cannot become clients yet. The server copies frames and repaints the front buffer directly, without double buffering, and focus changes do not reach the clients. `init` does not supervise the server. The reference PC has not run the desktop.
