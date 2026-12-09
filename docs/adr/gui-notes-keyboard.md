# Desktop decision — Route navigation keys to the focused client

The translated PS/2 decoder emits distinct events for the extended Left, Right, Up, Down, Home, End and Delete make codes. The display input register carries them as kind 3 with the code in its low byte. Codes 1 through 7 follow the order above. The display compositor forwards navigation events to the same focused client that receives text.

Surface protocol version 4 uses word 0x4e530004 and adds event kind 8 with the same code in its low byte. The existing text byte and pointer event encodings and frame layout stay in their existing format. The client library requires the advertised version before opening a surface. In the boot console and shell input paths, PS/2 Delete still produces byte 0x7f. End still returns the boot console to its live scrollback view. [Display grant](0085-user-space-desktop.md) · [Pointer protocol](gui-pointer-hover.md)

In Notes, Left and Right move by one character and can cross a row boundary. Up and Down keep the column where available and clamp it at the destination row's end. Home and End go to the current row edges. Delete removes the character at the caret, while Backspace removes the character to its left. The two rows retain their independent capacity. [Notes editing](gui-notes-editing.md)
