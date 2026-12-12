# GUI acceptance — Clipboard and text selection

[Clipboard decision](../adr/gui-clipboard.md)

| Criterion | Verification |
| --- | --- |
| Shift with caret keys selects, and clipboard keys have their own codes. | Host tests `shift_with_caret_keys_selects_and_clipboard_keys_have_their_own_codes` and `selecting_keys_round_trip_and_name_their_plain_move`. |
| The mailbox carries a copy in chunks and pastes it back; only the focused window may use it; a failed or foreign copy leaves the clipboard intact. | Host tests in `tests/tests/clipboard.rs`. |
| The editor selects, replaces a selection and pastes normalized UTF-8 up to its capacity. | Host tests in `tests/tests/text_editor.rs`. |
| Wrapped Terminal rows are told from ended lines. | Host test `transcript_rows_tell_a_wrapped_line_from_an_ended_one`. |
| The Files editor copies, pastes, selects with Shift and cuts. | `test-files`: Ctrl+A, Ctrl+C, Ctrl+V, Shift+Home, Ctrl+X and Shift+Left; the desktop logs copies of 11 and 5 bytes and a paste of 11, a screenshot checks the rows, the footer `Ln 3, Col 6  1 selected  Modified` and the selection colour, and the host reads the saved file. |
| The Terminal copies a pointer selection and pastes it. | `test-desktop`: a drag over `clip me`, Ctrl+C and Shift+Insert; the desktop logs a 7-byte copy and paste, and screenshots check the selection colour and the repeated command. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test clipboard --test keyboard --test text_editor --test terminal`
- `cargo xtask test-files`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-12 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 335 host tests passed.
- `test-files` logged copies of 11 and 5 bytes and a paste of 11 bytes, checked the rows `hello`, `world`, `hello`, the footer `Ln 3, Col 6  1 selected  Modified` and the selection colour, and read `hello\nworld\nhello\n` from the volume after the reboot.
- `test-desktop` logged `Desktop: window 3 copied 7 bytes` and `pasted 7 bytes` and checked the selected row and the repeated `echo clip me` output.
- The first full `cargo xtask test` failed after 737 s in `test-disk-io`, which this change does not touch: the victim made 0 requests in a period where the scenario requires its guarantee of 10. Two separate `test-disk-io` runs passed with 17 and 16. A second full `cargo xtask test` exited 0 in 714 s with 612 verification lines. The disk I/O threshold looks timing-sensitive under emulation; its cause was not investigated.
