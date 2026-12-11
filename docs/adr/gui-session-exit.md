# Desktop decision — Escape for windows and Exit to Console

In an ordinary session, Escape no longer ends Desktop. While the Apps menu, Settings or a window menu is open, Escape dismisses it as before. Otherwise Desktop sends the Escape byte to the focused window's client through the existing key event, and does nothing when no window is focused. The surface protocol already carries any byte, so clients that ignore Escape are unaffected.

The session leaves through a final Apps row, Exit to Console, below the applications and Installed Apps and above the capacity message. It is reachable with the pointer and with the keyboard launcher; End selects it. Choosing it closes the menu, reports `Desktop: exit to console` and ends the event loop through the same teardown Escape used: the server releases the display, closes its clients and destroys their buffers before the boot console returns.

Files gives Escape a meaning in each view. It cancels the name form, closes the text editor with the same unsaved-changes guard as Close, and returns from a preview to its folder. In a folder it does nothing.

The prototype layout in the probe image and the standalone `run-desktop` keep exiting on Escape, because their scenarios drive that path. The startup report still ends in `Escape closes.` as a stable marker for the harness.

The desktop server and its clients run on a one-page user stack, and this slice exposed how little headroom is left. Adding a third launcher link overflowed the server's stack in a hit test, and a new Files key arm overflowed the Files client's stack while it saved a name. The launcher now computes its links one at a time, and Files keeps its window state on the heap. The [user stack decision](kernel-user-stack.md) later gave the desktop program a 64 KiB stack.
