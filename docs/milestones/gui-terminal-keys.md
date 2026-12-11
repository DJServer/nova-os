# GUI acceptance — Terminal keys

[Terminal keys decision](../adr/gui-terminal-keys.md)

| Criterion | Verification |
| --- | --- |
| Ctrl with a letter gives its control byte, Tab a tab, and Alt+Tab still switches windows. | Host test `control_letters_give_control_bytes_and_tab_types_a_tab` and the updated Alt shortcut test. |
| Line editing and history behave as described. | Host tests `control_edits_cut_words_and_line_ends`, `history_walks_back_and_restores_the_edited_line` and `history_drops_the_oldest_lines_when_full`. |
| Tab, Up, Ctrl+C, Ctrl+D, Ctrl+U and Ctrl+L work in the Terminal. | `test-desktop`: `ec` and Tab give `echo `, Up and Enter repeat it, `xyz` and Ctrl+C echo `nova> xyz^C`, and `hello read` with `ab` and Ctrl+D reports 2 input bytes and prints `end of input` after `ab`. The rows are checked in a screenshot. |
| The cursor is visible. | The same screenshot checks the block cursor's colour after the typed command. |
| Page Up scrolls by a page. | `test-desktop` checks the first visible row after Page Up in a short window. |

## Reproduce

- `cargo test -p nova-tests --test keyboard --test terminal`
- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 332 host tests passed.
- `test-desktop` checked the Terminal rows `nova> echo hi`, `hi` (twice), `nova> xyz^C`, `nova> hello read` and `abend of input`, the kernel's `Task output: id=8 bytes=13 waits=0 input=2`, and the block cursor's colour.
- The full `cargo xtask test` exited 0 in 854 s with 604 verification lines.
