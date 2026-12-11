# GUI decision — Terminal keys: Ctrl, Tab, history, paging and a block cursor

## Context

The desktop Terminal edited one line with the arrow keys, and Up and Down scrolled its transcript a row at a time. The keyboard decoder ignored Ctrl, plain Tab and Page Up or Page Down reached no window, and the caret was a one-pixel underline drawn only while the window had focus, which users did not notice. Terminals people know offer a command history, Tab completion, Ctrl+C, Ctrl+D and a visible cursor.

## Decision

**Keyboard.** The PS/2 decoder in `nova_abi::keyboard` tracks both Ctrl keys. Ctrl with a letter gives that letter's control byte, 1 to 26, and Ctrl with any other key gives nothing. Plain Tab gives byte 9; Alt+Tab still switches windows. Page Up and Page Down become navigation keys 13 and 14 of the display input and of the surface protocol, so the focused window receives them. Control bytes travel as ordinary key bytes; the text widgets that accept only printable ASCII ignore them.

**Terminal.**

- Up and Down walk a history of entered commands, kept in a 2 KiB buffer (`nova_abi::terminal::History`) that drops the oldest lines when full and skips blank lines and repeats. The line being edited before the walk comes back after the newest. `history` lists it.
- Page Up and Page Down scroll the transcript by all visible rows but one.
- Tab completes the word before the caret: the first word from the Terminal's commands, the RAM catalog's programs and the installed packages, and later words from the entries of the directory the typed path names. One match is completed and followed by a space, or by `/` for a directory. Several matches extend the word as far as they agree, or else are listed below the line.
- Ctrl+C stops the running program, or drops the typed line, and echoes the line with `^C`.
- Ctrl+D passes the typed text, without a newline, to the running program and then ends its standard input.
- Ctrl+L clears the transcript. Ctrl+A and Ctrl+E move to the line's start and end, Ctrl+U and Ctrl+K delete to them, and Ctrl+W deletes the word before the caret.
- The cursor is a block in the prompt's colour with its character inverted while the window has focus, and a hollow block without focus.

Escape still stops a running program.

## Consequences

The Terminal behaves like a line-mode terminal for the common keys. Notes moves eight lines on Page Up and Page Down.

Limits:

- Ctrl with Shift, Alt or a non-letter key gives nothing, and the kernel's boot console ignores control bytes.
- The history lives as long as the Terminal window. It is not saved.
- Completion looks at no more than 64 directory entries and lists at most 32 matches.
- There is no mouse wheel, selection or clipboard.
