# Milestone 087 — Versioned client protocol with focus and pointer events acceptance

Built on `main` at `1a74100d0e4a581c7dacc04c79ba5b9859770d1d`. [ADR 0087](../adr/0087-client-events.md) defines the surface header, the event encoding, the routing rules and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Surfaces carry a protocol version. | The server writes `0x4e530001` and the 96 by 40 size word before each grant. With the server writing another version, both clients exit without drawing and no `window 1 frame 1` appears. |
| Each client starts with its focus. | The first frames already show the focus bar on the second client and none on the first. Without the initial focus events, the capture after `hi` lacks the bar. |
| Focus changes reach both clients. | The press that focuses window 1 makes its client draw frame 2 with the bar, and the second client draws its next frame without it. Without focus events on change, frame 2 of window 1 never arrives. |
| Presses reach the client under the pointer, in surface coordinates. | A press at screen 635,325 is reported as `Desktop: window 2 surface press at 60,30`, and the capture shows the mark centered on that pixel. Sending the press to the other client leaves no mark. |
| Presses outside a surface reach no client. | The press on window 1's body outside its surface reaches no client: the run routes exactly one press. Routing every body press fails that check, and the host test catches the same mutation. |
| Keys still reach only the focused client. | `h`, `i` and `x` arrive in the second client, and the capture after the fault shows `hix`. The guest reports no dropped event. |
| The protocol is host-tested. | Host tests cover event encoding and rejection of unknown words, the version and size check, the event ring with full and wrapped counters, and the mapping of screen points to the pixel that `render_with` draws there. Moving the mapped origin onto the border fails them. |
| Preserve earlier behavior. | The ADR 0085 phase, the ADR 0086 fault isolation and teardown, and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test surface --test display` runs the host tests.
- `cargo xtask test-desktop` runs all desktop phases. Captures of the client phase are in `target/genesis/serial-console-desktop-probe.desktop-{clients,isolated}.ppm`, and the serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo xtask console --display`, then `run desktop`, opens the desktop with clients interactively.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test surface --test display` | Exit 0. Nine surface tests and five display tests passed. |
| `cargo xtask test-desktop`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. The client phase reported `window 1 frame 1`, `window 2 frame 1` to `frame 3`, then `press at 248,358 on window 1 body; focus window 1`, `window 1 frame 2` and `window 2 frame 4`. After the first client's fault it reported `press at 635,325 on window 2 body; focus window 2`, `window 2 surface press at 60,30`, frames 5 and 6 of window 2 and `Desktop closed: 18 pointer packets.`. |
| `cargo xtask test` | Exit 0. All 155 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without focus events on change, the guest never reported `window 1 frame 2`. Without the initial focus events, the second client's bar was missing in the first capture. With presses sent to the other client, the mark was missing. With the server writing protocol version 2, no `window 1 frame 1` appeared. With every body press routed, the guest routed more than one press and a host test failed. With the mapped origin on the border, a host test failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The protocol carries presses of the primary button only, without motion, release or other buttons. The server still starts a fixed pair of clients with fixed surfaces. Window creation, resizing, closing and double buffering remain open, as do applications from the package store as clients and supervision of the server by `init`. The reference PC has not run the desktop.
