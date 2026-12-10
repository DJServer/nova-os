# Desktop decision — Keyboard access to Apps

**F10** toggles Apps and selects the first available action when opening. **Up** and **Down** wrap through enabled entries in reading order. **Home** and **End** jump to the first and last. **Enter** uses the same action as a pointer click. This includes the Installed Apps link, its Back and More controls and all launchable rows. On entering a package page, the first launchable package is selected. Navigation links remain available while every window slot is occupied.

The keyboard selection draws an accent stripe and follows the current page. Pointer movement or a press hands selection back to the pointer. Escape or F10 dismisses the menu and returns input to the active window. The menu retains ordinary typed bytes and navigation input while open. Launch authority, package lookup, window limits and client teardown use the existing Desktop paths.

The translated PS/2 decoder emits one Menu event per F10 press. The display grant carries it as navigation code 8 in the existing input register. Boot and shell console input continue to ignore it. The compositor consumes it before client routing, and the window surface accepts only the existing editor navigation codes 1 through 7. This keeps the installed application protocol and the keyboard focus boundary intact.

The SDK QEMU fixture opens and dismisses Apps without moving the pointer, then types into Notes to verify that input returned. It opens Apps again, captures the highlighted Installed Apps entry and uses Enter to launch its external package. The existing Installed Apps scenario continues to test the pointer path.
