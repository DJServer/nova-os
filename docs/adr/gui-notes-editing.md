# Desktop decision — Edit the Notes rows at a visible caret

Notes keeps two fixed printable-ASCII rows, each with a capacity of 15 characters. The model stores the caret row and insertion column. A click in an edit row chooses the closest insertion column and caps it at the end of the row, so clicking after the last character creates no gap. A focused Notes window draws the caret between glyphs. Hover still previews the row under the pointer independently of the caret.

Text insertion shifts the suffix to the right. Backspace and the erase byte remove the character immediately to the left and shift the suffix back. A full row ignores insertion and remains editable through deletion. Enter moves to the end of the next row when present. Backspace from an empty second row moves back to the end of the first. The two rows keep their independent capacity.

The window uses the existing press, hover and key events from surface protocol version 3. The editor keeps the note in the client process for the duration of its window session. [Desktop hover decision](gui-pointer-hover.md)
