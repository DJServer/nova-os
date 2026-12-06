# Milestone 085 — User-space desktop with a display grant acceptance

Built on `main` at `4593178432f71a474e248cb77d4b6d46e22b36c2`. [ADR 0085](../adr/0085-user-space-desktop.md) defines the display grant, the framebuffer mapping, the shared drawing code and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The desktop runs in user space. | `desktop.elf`, a 25 KiB Rust program, draws the desktop through its own mapping and reads input through the grant. The kernel `desktop` command is gone. |
| Only the granted task gets the display. | `run desktop.elf` prints `Display access denied.` and exits with status 1, without an attach. `run-desktop desktop.elf` attaches at `0x8000000000`. |
| The framebuffer is mapped for user mode, and only there. | The attach installs one top-level entry that points to tables built at boot. A write to the mapping from ring three paints the screen. |
| Input reaches the holder. | The drag and focus sequence of Milestone 084 produces the same reports: `press at 542,252 on window 2 title`, `window 2 moved to 368,283`, the text `"nova"` and `focus window 1`. |
| The console stays off the screen while the desktop runs. | The strip where the console starts each line keeps the desktop color in the capture after the drag, although the desktop's reports were written to the console. |
| Exit returns the screen. | Escape ends the program. Retirement prints `Display release: task=2`, and the capture shows the console with its history, including the desktop's reports. |
| The drawing code is shared and host-tested. | Host tests check event and layout encoding, the rendered colors of the desktop, windows and cursor, and that a repaint touches exactly its damage rectangle. |
| Preserve earlier behavior. | The keyboard and scrollback guest and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test display --test pointer --test keyboard` runs the host tests.
- `cargo xtask test-desktop` builds `target/genesis/serial-console-desktop-probe.img` and runs the desktop guest. Captures are in `target/genesis/serial-console-desktop-probe.desktop-{dragged,raised,console}.ppm`, and the serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo xtask console --display`, then `run shell` and `run-desktop desktop.elf`, opens the desktop interactively.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test display --test pointer --test keyboard` | Exit 0. Five display tests, seven pointer and desktop tests and three keyboard tests passed. |
| `cargo xtask test-desktop`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. The console guest reported 19 boot page-table frames. For the 1280x800 screen, five of them are the display tables by construction: the private top-level table, a PDPT, a directory and two leaf tables. The guest printed `Display attach: task=2 address=0x8000000000 1280x800`, the same desktop reports as Milestone 084, `Desktop closed: 13 pointer packets.` and `Display release: task=2` before `Program exited.` |
| `cargo xtask test` | Exit 0. All 146 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without the grant check, the plain `run desktop.elf` attached the display and the shell never returned. Without the user bit on the display mapping, the desktop faulted on its first pixel and never reported its layout. Without the release at retirement, the guest printed no release. With the console still drawing while the desktop held the display, the desktop's own reports appeared at 16,178 in the drag capture. That case passed before the strip check was added. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

One task at a time holds the whole framebuffer and all PS/2 input, and draws directly into the front buffer through an uncached mapping. Client applications, surfaces in shared buffers, presentation and focus protocols, double buffering, routing input by focus and supervision by `init` remain open. The grant covers framebuffers up to 1 GiB whose width, height and pitch fit 16 bits. The reference PC has not run the desktop.
