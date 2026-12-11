# GUI acceptance — Russian text

[Cyrillic text decision](../adr/gui-cyrillic.md)

| Criterion | Verification |
| --- | --- |
| Russian letters convert between UTF-8 and cells, and other characters become `?`. | Host tests in `tests/tests/text.rs`, including a character split between two writes and invalid UTF-8. |
| Every Russian letter has a glyph. | Host test `every_russian_letter_has_a_glyph`. |
| Alt+Shift switches layouts; Ctrl, Caps Lock and Alt+Shift+Tab still work. | Host test `alt_shift_switches_to_the_russian_layout_and_back`. |
| The editor loads and saves UTF-8, and widgets accept Russian cells. | Host tests in `text_editor.rs`, `terminal.rs` and `notes.rs`. |
| Russian typed in the Terminal shows and reaches a program as UTF-8. | `test-desktop`: Alt+Shift, `echo привет` and `hello read` with `мир`; the desktop logs `Desktop: layout RU` and `EN`, the kernel reports 12 input and 16 output bytes, and a screenshot checks the rows `привет`, `мир` and `got: мир`. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test text --test keyboard --test text_editor --test terminal --test notes`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 340 host tests passed.
- `test-desktop` logged `Desktop: layout RU` and `Desktop: layout EN`, reported `Task output: id=9 bytes=16 waits=0 input=12`, and checked the rows `nova> echo привет`, `привет`, `мир`, `got: мир` and `bye` in a screenshot.
- The full `cargo xtask test` exited 0 in 871 s with 605 verification lines.
