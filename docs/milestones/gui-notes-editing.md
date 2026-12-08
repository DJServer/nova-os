# Desktop acceptance — In-place notes editing

First tested on `main` at `85598532be8c26db7a2322f2cf262a1c4aaa7473`, then integrated with Milestone 112 at `8e49607dcd3b542eebc3ad9cde284dc50fe4921a`. [Notes editing decision](../adr/gui-notes-editing.md)

| Criterion | Evidence |
| --- | --- |
| Position a visible caret with a click. | In QEMU, a press at surface coordinate 10,27 places the caret between `o` and `k` in the second row. The capture is taken with the pointer moved away. |
| Preserve the suffix when inserting or deleting. | Type `x` to form `oxk`. Backspace restores `ok`. Captures check both the trailing character and the moving caret. |
| Keep editing within the row bounds. | Host tests cover insertion and deletion at the caret, clicks beyond the end, invalid rows, an insertion when full, and the existing Enter and Backspace row navigation. |
| Preserve desktop behavior. | The same QEMU guest repeats focus, pointer drags, resizes, hover, application failure and desktop restart. |

## Reproduce

- `cargo test --locked -p nova-tests --test notes` checks the text model.
- `cargo xtask test-desktop` runs the QEMU desktop scenario. The image writes `desktop-notes-caret.ppm`, `desktop-notes-inserted.ppm` and `desktop-notes-deleted.ppm` next to the probe image under `target/genesis`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` cover integration.

## Observed results

2026-12-08, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The desktop guest used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo test --locked -p nova-tests --test notes` | Exit 0. All eight tests passed, including three new caret and editing cases. |
| `cargo xtask test-desktop` | Exit 0. QEMU reported a release at 10,27 and exited 59 after `halt`. The captures matched the caret, `oxk` after typing, and `ok` after Backspace. |
| `cargo xtask check` | Exit 0. Formatting, host Clippy and the freestanding check matrix passed. |
| `cargo xtask test` | Exit 0. All 225 host tests and 88 QEMU scenarios passed, including the desktop, SMP and ordinary no-VGA boot with replies 42 and 118. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## After integration with Milestone 112

`cargo xtask test-desktop` and `cargo xtask check` both exited 0. `cargo xtask test` exited 0 with 226 host tests and 89 QEMU scenarios passing. The run included the same editing captures, the four-vCPU domain and tenant tests with ordinary tasks running on APs, the 256-vCPU probe and ordinary no-VGA boot with replies 42 and 118. `cargo xtask image` built `target/genesis/novaos.img` and exited 0.

## Scope

The editor supports two ASCII lines per session. A click positions the caret. The compositor uses its existing client protocol and capabilities.
