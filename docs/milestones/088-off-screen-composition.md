# Milestone 088 — Off-screen composition in the desktop server acceptance

Built on `main` at `f6f04bc281d4b514930eaaecb00bfa022e77bfd8`. [ADR 0088](../adr/0088-off-screen-composition.md) defines the bands, the composition order, the accounting and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The server composes off-screen. | `desktop.elf` renders each repaint into a 56 KiB band from its task heap and copies finished rows to the framebuffer. The program is 37 KiB. |
| Every damaged framebuffer pixel is written once. | In the `run-desktop` phase the server reported `18 repaints, 2444864 damaged pixels, 2444864 framebuffer writes.` In the `run desktop` phase it reported `25 repaints, 3037132 damaged pixels, 3037132 framebuffer writes.` |
| The picture is unchanged. | Every capture check of Milestones 084 to 087 passes on the composed screen: dragged and raised windows, focus colors, the restored console, client surfaces, focus bars and the press mark. |
| Clients do not pay for the band. | Each desktop task, server and clients alike, still retires 17 frames, as before this milestone. The heap pages the server allocates are released with its heap. |
| Composition is host-tested. | Host tests check band clipping with overflowing rectangles, and compose the desktop through bands of whole rows, partial rows, narrow columns and single pixels. Each produces the same pixels as direct rendering, writes every damaged pixel once and writes nothing outside the damage. |
| Preserve earlier behavior. | The keyboard and scrollback guest and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test display --test surface` runs the host tests.
- `cargo xtask test-desktop` runs both desktop phases and checks both paint summaries. The serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM and a 1280 by 800 framebuffer.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test display --test surface` | Exit 0. Seven display tests and nine surface tests passed. |
| `cargo xtask test-desktop`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. Both paint summaries reported as many framebuffer writes as damaged pixels, with the counts above. |
| Overdraw without composition | With the server rendering straight into the framebuffer, as in Milestone 087, the `run-desktop` phase reported `18 repaints, 2444864 damaged pixels, 6138074 framebuffer writes.`: 2.51 writes per damaged pixel. The harness rejected that run. The damaged-pixel count was the same in every run of this phase here, with and without composition. |
| `cargo xtask test` | Exit 0 on the second run. All 157 host tests and 82 QEMU scenarios passed, the desktop guest among them. The first run failed in the earlier shell probe: the kernel line `Task wait: id=13 blocked` split the program line `Heap allocator OK` on the serial port, so the probe did not find the line. That probe and its code are unchanged here; the interleaving of task and kernel output remains open. |
| Mutations | Rendering straight into the framebuffer failed the paint summary check in the guest. Skipping the partial last band, ignoring the band's left edge and dropping the copy of finished bands each failed the host tests. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Composition removes overdraw and intermediate colors within a band, but bands reach the screen one after another without synchronization to the display, so a moving window can still tear between bands. Client surfaces are still single-buffered under the presentation handshake of ADR 0086, and their frames are still copied by the server. The kernel console still draws directly. The reference PC has not run the desktop.
