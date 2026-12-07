# Milestone 092 — Pointer drags in client surfaces acceptance

Built on `main` at `39f641b66eeaab3211071c848ab220525fe2bdfc`. [ADR 0092](../adr/0092-surface-drags.md) defines protocol version 2, the grab, move coalescing and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A press on a surface holds the pointer for its client. | The guest reported `Desktop: window 1 surface press at 10,30`, and the capture showed the stroke the first client drew from the moves it received. |
| Moves arrive in surface pixels. | The capture showed the stroke along 10,30 to 40,30 and 40,30 to 40,10, and the background beside it. Without move events, or with moves never queued, the guest reported 0 moves and failed. Starting each line at the move instead of the stroke's end left the first leg blank. |
| Points off the surface are clamped. | The release off the right edge was reported at 95,10, and the stroke reached the edge column. Host tests clamp points beyond every edge. |
| The release ends the grab. | The guest reported the release with its move count, and the capture showed the release square. Without release events, the square was missing. |
| Moves cannot flood the ring. | At most one move per client waits outside the ring, replaced by newer moves. No event was dropped in the drag. |
| Clients check the protocol. | The protocol word is 0x4e530002; host tests require clients to refuse 0x4e530001. |
| Preserve earlier behavior. | Every desktop phase of Milestones 085 to 091 and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo xtask test-desktop` runs all desktop phases. The serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`, and the drag capture in `target/genesis/serial-console-desktop-probe.desktop-drag.ppm`.
- `cargo test -p nova-tests --test surface` runs the protocol, grab and stroke tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-desktop`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. The drag reported `Desktop: window 1 surface release at 95,10 after 4 moves`. |
| `cargo xtask test` | Exit 0. All 166 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without move events, or with moves never queued, the guest reported 0 moves. Without release events, the release square was missing. Starting each line at the move left the first leg blank. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the primary button grabs, and hover motion is not sent. The server coalesces moves, so a client sees a line of the pointer's path, not every packet. The notes application ignores drags. Window drags by the title bar and presses outside a surface are unchanged. The reference PC has not run the desktop.
