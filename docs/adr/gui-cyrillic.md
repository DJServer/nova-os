# GUI decision — Russian text in the desktop

## Context

The desktop showed and accepted only ASCII. The 5x7 font had no Cyrillic, the keyboard decoder had one layout, and every text widget, the Terminal transcript and the editor's file loader replaced other bytes with `?`. Russian-speaking users could not type or read their language.

## Decision

**Character cells.** Text widgets keep one byte per character cell, as they did: printable ASCII and the Russian letters of Windows-1251, 0xC0 to 0xFF for А to я, 0xA8 for Ё and 0xB8 for ё. `nova_abi::text` converts between cells and UTF-8, with a streaming decoder that keeps a character split between two writes. A character without a cell, or a byte that is not valid UTF-8, becomes `?`. One byte per cell keeps the caret, wrapping, column and paint arithmetic of every widget unchanged; full Unicode text would need character-aware widgets and a larger font. The font gains 66 glyphs for the Russian alphabet.

**Boundaries use UTF-8.**

- The editor in Files loads UTF-8 and saves UTF-8. It opens files up to 16 KiB, since a Russian letter takes two bytes, and still holds 8 KiB of cells.
- The Terminal decodes program output and `cat` output as UTF-8, passes commands, arguments and typed program input as UTF-8, and keeps typed lines and history as cells.
- File names stay ASCII: Files refuses a name with other characters as an invalid path instead of failing.

**Keyboard.** Releasing Alt+Shift, with no other key between, switches the decoder between the Latin and the Russian layout on the standard ЙЦУКЕН positions. The Russian layout puts `.` and `,` on the slash key and Ё on the grave key, and leaves digits and other symbols as they are. Caps Lock and Shift apply to Russian letters. Ctrl with a letter key gives the Latin control byte in either layout, so Ctrl+C still works. Alt+Shift+Tab still switches windows and keeps the layout. The decoder reports a switch as display navigation code 15 or 16, and Desktop shows `EN` or `RU` left of the taskbar clock.

**Kernel.** Console writes of a program whose output its parent captures may carry tabs and bytes 0x80–0xFF, so a program in the Terminal can print UTF-8. Console writes to the serial line keep the ASCII rule.

## Consequences

Users can type, read, edit and save Russian text in the Terminal, Notes and the Files editor.

Limits:

- Only ASCII and the Russian alphabet have cells. Other languages, symbols such as `№` and `€`, and emoji show as `?` and are lost if the file is saved from the editor.
- The layout lives in the kernel's keyboard decoder. Desktop starts by showing `EN` and learns of switches only while it runs, so a switch made at the boot console is not shown.
- The boot console, the user shell and the kernel's framebuffer console remain ASCII.
- The indicator takes taskbar width, so with all eight buttons a long window label is cut sooner.
