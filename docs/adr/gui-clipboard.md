# GUI decision — Clipboard and text selection

## Context

The desktop had no clipboard. Text could not move between windows or within the Files editor, and the Terminal's output could not be copied. The keyboard decoder dropped Shift on caret keys, so no window could select with the keyboard.

## Decision

**The server keeps the clipboard.** Desktop's server holds one clipboard of UTF-8 text, at most 16 KiB. Windows reach it through a mailbox in their surface buffer; the kernel gains no call and no state. Only the focused window may copy or paste: the server refuses a request from any other window, so a background window can neither read the clipboard nor replace it. A window only asks in answer to a key the user pressed in it. Child programs of the Terminal have no surface and cannot reach the clipboard; the Terminal types pasted text into their input itself. The server logs the size of each copy and paste, never the text.

**The mailbox.** Surface version 6 used 3872 of the buffer's 4096 words; the mailbox takes words 3872 to 4067 of the unused rest, so older clients, which leave it zero, keep working without a version change.

- Word 3872: the client's request, a sequence number in bits 31–4 and the operation in bits 3–0, 1 to put and 2 to get. The client writes the argument and data first and the request word with release ordering.
- Word 3873: the argument. A put carries its length in bits 15–0, bit 16 for the first chunk and bit 17 for the last. A get carries a byte offset into the clipboard.
- Word 3874: the server's reply, the request's sequence number in bits 31–4 and a status in bits 3–0: 1 done, 2 denied, 3 invalid and 4 full. The server writes it last, with release ordering.
- Word 3875: a get's chunk length in bits 15–0, and bit 17 when the chunk ends the clipboard.
- Words 3876–4067: up to 768 bytes of data, little-endian in each word.

One request is outstanding at a time and the client waits for its reply, yielding. Text longer than a chunk takes several requests. A copy fills a second buffer and replaces the clipboard only with its last chunk, so a failed or overlong copy leaves the clipboard as it was. Another window cannot continue a copy it did not start. The server notices a request when its word changes and keeps the last word it took per window, not in the shared buffer.

**Keys.** The decoder reports Shift with Left, Right, Up, Down, Home and End as navigation codes 17 to 22, Select Left to Select End. Code 23 is Copy, from Ctrl+Shift+C or Ctrl+Insert; 24 is Paste, from Ctrl+Shift+V or Shift+Insert; 25 is Cut, from Ctrl+Shift+X or Shift+Delete. Ctrl with C, V, X and A still gives control bytes 3, 22, 24 and 1, which the editor uses as copy, paste, cut and select all. Places without a selection treat a selecting key as its plain move.

**Files editor.** A selection runs from an anchor to the caret. Shift with a caret key or a pointer drag selects, Ctrl+A selects all, and typing, Backspace, Delete and paste replace the selection. Left or Right ends a selection at its start or end. Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste; Ctrl+S saves. Pasted text is normalized like a loaded file and cut at the editor's capacity. The footer counts the selected characters. A paste into a name field takes the first line's printable ASCII.

**Terminal.** A pointer drag over the output selects it; a new press, typing, new output or a resize drops the selection. Ctrl+C copies when there is a selection and interrupts otherwise; Ctrl+Shift+C and Ctrl+Insert copy. Wrapped rows join without a line break. Ctrl+V, Ctrl+Shift+V and Shift+Insert paste. At the prompt only the first line of pasted text goes in, so a paste never runs a command by itself; a running program receives every line, each as if typed and entered.

## Consequences

Users can select, copy, cut and paste text in the Files editor, copy Terminal output, and paste into the Terminal, the editor and name fields, across windows.

Limits:

- The clipboard holds text only, at most 16 KiB of UTF-8, and only while the desktop runs; it is not shared with the boot console.
- Notes, a two-line demonstration editor, has neither selection nor clipboard; [Notes selection](gui-notes-selection.md) later added both.
- The Terminal selects only its output, not the line being typed. There is no double-click word selection, and a drag above the editor's first visible row does not scroll it.
- There is no undo; [Undo and wheel](gui-undo-wheel.md) later added it to the Files editor.
- The clipboard's two 16 KiB buffers live in Desktop's image, whose window applications therefore carry 32 KiB more zeroed memory.
- A window waits for the server's reply while it copies or pastes; a server that stops answering costs the window a bounded number of yields and an error message.
