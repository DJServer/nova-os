# GUI acceptance — Undo in the editor and the mouse wheel

[Undo and wheel decision](../adr/gui-undo-wheel.md)

| Criterion | Verification |
| --- | --- |
| Undo takes typing back a word at a time, Backspace and Delete runs as one step each, and a paste over a selection as one action; redo restores them; a new edit drops redo. | Host tests in `tests/tests/text_editor.rs`. |
| Undoing to the saved text clears Modified; a full journal forgets the oldest actions and an oversized edit clears it. | Host tests `a_caret_move_or_a_save_ends_a_typing_run` and `a_full_journal_forgets_the_oldest_actions_and_an_oversized_one_clears_it`. |
| The wheel scrolls the editor's view without moving the caret. | Host test `the_wheel_scrolls_the_view_without_moving_the_caret`. |
| A wheel mouse's four-byte packets decode with signed notches; the wheel travels in the input register and the surface event. | Host tests `a_wheel_mouse_sends_four_byte_packets_with_signed_notches`, `input_events_round_trip_through_one_register` and `wheel_events_round_trip_with_clamped_signed_notches`. |
| The compositor reports the wheel only over a window body without a held button, and does not change focus or order. | Host test `the_wheel_over_a_body_reports_without_changing_focus_or_order`. |
| Ctrl+Shift+Z is Redo; Ctrl+Z and Ctrl+Y stay control bytes. | Host test `shift_with_caret_keys_selects_and_clipboard_keys_have_their_own_codes`. |
| Ctrl+Z and Ctrl+Shift+Z work in the Files editor in the guest. | `test-files`: captures after each key check the rows and the footers `Ln 4, Col 6  Modified` and `Ln 4, Col 1  Modified`. |
| QEMU's PS/2 mouse reports the wheel, and the Terminal under the pointer scrolls. | `test-desktop`: `mouse_move 0 0 1` and `mouse_move 0 0 -1` over the Terminal after the flood; the desktop logs both wheel events, and captures compare the output rows. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test text_editor --test pointer --test display --test surface --test keyboard`
- `cargo xtask test-files`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-12 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 345 host tests passed.
- `test-files` printed `Desktop editor: Ctrl+Z undid the cut and Ctrl+Shift+Z redid it.` and read the unchanged `hello\nworld\nhello\n` after the reboot.
- `test-desktop` logged `Desktop: window 3 wheel -1 at 190,50` and `Desktop: window 3 wheel 1 at 190,50`; the first five output rows reappeared three rows lower and returned, so QEMU's mouse answered device ID 3.
- The full `cargo xtask test` exited 0 in 904 s with 614 verification lines.
