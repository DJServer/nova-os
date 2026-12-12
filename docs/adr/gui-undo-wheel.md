# GUI decision — Undo in the editor and the mouse wheel

## Context

The Files editor could not take back an edit: a wrong cut or paste could only be repaired by hand or by closing without saving. The PS/2 driver read three-byte mouse packets, so a wheel mouse scrolled nothing; long Terminal output, file lists and texts could be read only with the keyboard.

## Decision

**Undo history.** `TextEditor::with_history` takes a caller-owned journal next to the text buffer; `TextEditor::new` keeps none. Every change is recorded as the bytes it inserted or removed and their offset, so undo and redo replay exact edits instead of keeping copies of the text. The undo stack grows up from the journal's start and the redo stack down from its end. A record holds a header, its bytes and a copy of the header as a trailer, so each stack can read its top; moving a record between the stacks never changes its size, so undo and redo never run out of room. A new edit empties the redo stack and drops the oldest actions until its record fits; an edit larger than the whole journal clears the history.

**What one undo takes back.** The edits of one user action are joined: a paste or typed key that replaces a selection undoes as one step. Typed characters extend the previous record while the caret has not moved, through a word and the spaces after it, so undo goes back a word at a time; a line break starts a new step. A run of Backspace or of Delete is one step. Saving also ends a run. Undo puts the caret where the edit was, after restored text; redo puts it after inserted text or where text was removed.

**Modified state.** The editor counts the actions applied since loading, less those undone, and remembers that count at loading and saving. The text is unmodified when the count matches, so undoing back to the saved text clears "Modified". A new edit after undoing past the save makes the saved text unreachable.

**Keys.** In the Files editor, Ctrl+Z undoes and Ctrl+Y or Ctrl+Shift+Z redoes. Ctrl+Z and Ctrl+Y are control bytes 26 and 25; Ctrl+Shift+Z becomes navigation code 26, Redo, so it is told from Ctrl+Z. The Files journal is 24 KiB, three times the 8 KiB text, so replacing the whole text stays undoable.

**The wheel.** The driver asks the mouse for the IntelliMouse protocol: sample rates 200, 100 and 80, then Get Device ID. A mouse that answers 3 sends four-byte packets whose last byte is the wheel movement; the sample rate then returns to 100. A mouse that answers otherwise keeps three-byte packets and reports no wheel. The display input event carries the wheel as a signed byte in bits 47–40, positive toward the user.

**Routing.** The compositor reports a wheel turn over a window's body, without a held button or a drag, and the server sends a surface event, kind 10, to the client under the pointer with the surface pixel and the notches clamped to −8…7. As in other desktops, the wheel scrolls the window under the pointer without focusing or raising it. Turns over titles, the taskbar or the desktop are ignored. Clients that do not know kind 10 drop it, so the surface protocol keeps version 6.

**Clients.** One notch scrolls three lines. The Files list, its preview and the editor scroll their view; the editor's caret stays where it is and comes back into view with the next key. The Terminal scrolls its output like Page Up and Page Down, three rows at a time. Notes, two fixed lines, ignores the wheel.

## Consequences

Edits in the Files editor can be undone and redone, and a wheel mouse scrolls Files and the Terminal.

Limits:

- Undo exists only in the Files editor, not in name fields, Notes or the Terminal's prompt line. The history ends when another file is opened or the window closes.
- Undo restores text and the caret, not a selection.
- The oldest actions are forgotten when the 24 KiB journal is full; typing costs 18 bytes a word beyond its text.
- The horizontal wheel and the fourth and fifth buttons (device ID 4) are not used. A USB mouse works only through the firmware's PS/2 emulation, as before.
- The launcher's installed-app pages and the settings panel do not scroll with the wheel.
