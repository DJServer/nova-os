# Milestone 091 — Window applications from the RAM filesystem acceptance

Built on `main` at `105fbfa2d94794780d9419e7c32d40197a91a6b7`. [ADR 0091](../adr/0091-window-applications.md) defines the window library, the notes application, the spawn rules and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| Clients use a shared window library. | The test client and `notes.elf` both run through `nova_user::window::run`, and the server views its surfaces with `nova_user::window::surface_at`. The client phase of Milestones 086 and 087 still passes on the library. |
| A packaged application opens a window. | The serial log showed `Task spawn: id=3 executable=3`, `notes.elf` in the console image's catalog, and the captures showed its `NOTES` label in window 2. |
| The application edits two lines. | After `x`, Enter, `o` and `k`, the isolated capture showed `hix` on the first line and `ok` on the second. Host tests cover appending, full lines, Enter on the last line, Backspace joining back to the first line and ignored bytes. |
| The server finds applications by name. | Without operation 5 for the desktop server, window 2 fell back to the second test client and the guest failed on the spawn check. |
| The server cannot start the shell. | Selection 0 still names the server's own image, so catalog entry 0 is unreachable. Treating every selection as the server's own image started a second server instead of `notes.elf`, window 2 never reported a first frame, and the guest failed. |
| Preserve earlier behavior. | Every desktop phase of Milestones 085 to 090 and every other console, storage, network and SMP scenario pass. |

## Reproduce

- `cargo xtask test-desktop` runs all desktop phases. The serial log is in `target/genesis/serial-console-desktop-probe.desktop.serial`.
- `cargo test -p nova-tests --test notes` runs the notes model tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-desktop`, alone and within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 162 host tests and 82 QEMU scenarios passed, the desktop guest among them. |
| Mutations | Without Enter in the notes model, the isolated capture had no `o` on the second line. Without operation 5 for the desktop server, the spawn check failed. Treating every selection as the server's own image left window 2 without a first frame. Without Backspace joining back to the first line, a host test failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The server starts exactly one application, `notes.elf`, in window 2. It does not launch applications on request, from the package store or the disk, and the notes are lost when the desktop closes. The RAM filesystem holds at most four files, so the console image has no room for another application. The reference PC has not run the desktop.
