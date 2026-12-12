# GUI acceptance — Terminal history across sessions and Notes selection

[Terminal history decision](../adr/gui-terminal-history.md) · [Notes selection decision](../adr/gui-notes-selection.md)

| Criterion | Verification |
| --- | --- |
| The history record round-trips, keeps its file length when shorter, and refuses bytes that are not lines or a damaged checksum. | Host test `terminal_history_round_trips_shrinks_and_rejects_damage`. |
| A history saved as lines restores into a new Terminal, and Up walks it. | Host test `history_saves_as_lines_and_restores_into_a_new_session`. |
| Programs run from the Terminal cannot spawn, so they cannot call Terminal history. | Host test `the_terminal_runs_programs_that_read_data_but_cannot_spawn`. |
| A reopened Terminal loads the saved history and Up recalls the last command of the closed window. | `test-desktop`: the kernel logs `Terminal history: load 155 bytes` for the second window; a capture checks `notes` after the prompt. |
| Notes selects with Shift and the pointer, replaces and deletes a selection, copies with a line feed between lines and pastes up to each line's room. | Host tests in `tests/tests/notes.rs`. |
| Notes cuts and pastes through the clipboard in the guest. | `test-desktop`: Shift+End, Ctrl+X and Ctrl+V; the desktop logs a 1-byte copy and paste, and captures check the selection colour and the restored row. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test data_vfs --test terminal --test notes --test authority`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-12 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 350 host tests passed.
- `test-desktop` logged the first Terminal's `load 0 bytes`, saves after each command, `load 155 bytes` for the reopened Terminal, and `Desktop: window 2 copied 1 bytes` and `pasted 1 bytes` for Notes.
- The full `cargo xtask test` exited 0 in 899 s with 614 verification lines.
