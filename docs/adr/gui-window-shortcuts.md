# Desktop decision — Keyboard window shortcuts

**Alt+Tab** activates the next open window in taskbar order, and **Alt+Shift+Tab** activates the previous one. The cycle wraps, skips closed slots and restores minimized windows with their original state and geometry. Closed pinned shortcuts remain available from the taskbar. The existing taskbar and title colors show the active window. **Alt+F4** closes the focused window through the title-bar action. An opted-in client receives its cooperative close request. Another deliberate close can force a pending client to exit.

The compositor ignores these shortcuts while Apps or Settings is open, or while the primary mouse button holds a gesture. Focus changes use the same Desktop model and client routing as clicking the taskbar. Switching leaves each task and surface in its existing slot. Closure keeps the original rules for collection and grant release.

The translated PS/2 decoder tracks the two Alt keys independently and uses the existing Shift state for reverse Tab. It emits one command per Tab or F4 press, which prevents typematic repeat from forcing a cooperative close while the operator holds F4. The display grant carries these commands as navigation codes 9–11. The surface decoder accepts the existing editor commands 1–7, and the text console ignores the new chords. The display input path and task permissions use the existing kernel operations.

The regular SDK QEMU guest switches a live package to a minimized state and back, sends a character and Space to a different window, then verifies the package's preserved counter and closes it with Alt+F4. The Desktop probe uses Alt+F4 to force a window that ignored a title-bar close request.
