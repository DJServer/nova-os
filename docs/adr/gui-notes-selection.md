# GUI decision — Selection and clipboard in Notes

## Context

The clipboard (docs/adr/gui-clipboard.md) reached the Files editor and the Terminal, but Notes, the two-line demonstration editor, could neither select nor copy and paste.

## Decision

**Selection.** The Notes model gains an anchor. Shift with a caret key, or a pointer drag over the rows, selects from the anchor to the caret; Ctrl+A selects both lines. A click or a plain caret move drops the selection. Typing, Backspace, Delete and a paste replace it. The two lines stay separate: deleting a selection that spans them empties the end of the first and the start of the second without joining them.

**Clipboard.** Ctrl+C and Ctrl+X copy and cut, as do Ctrl+Shift+C, Ctrl+Insert, Ctrl+Shift+X and Shift+Delete; Ctrl+V, Ctrl+Shift+V and Shift+Insert paste. A copy joins the selected parts of the lines with a line feed and sends UTF-8. A paste continues at the start of the next line after a line feed and drops what does not fit a line's 15 cells or goes past the last line. Notes uses the clipboard SDK, so only the focused window may copy or paste, as for every client.

**Display.** The selected cells are painted on a lighter band behind the text, on each wrapped row they cover.

## Consequences

Text moves between Notes, the Files editor and the Terminal.

Limits:

- Notes still holds two lines of 15 characters and keeps nothing after its window closes.
- Notes has no undo and does not scroll.
