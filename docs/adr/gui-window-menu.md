# Desktop decision — Window actions menu

Right-click an open window's taskbar button to show its actions above the taskbar. Alt+Space opens the active window's menu with a keyboard selection. Opening a menu leaves the window's focus and visibility as they were. A visible window offers Minimize, Maximize or Restore Size, and Close. A minimized window offers Restore and Close, so the operator can close it directly from the taskbar. A pending close offers Force Close.

The compositor owns the menu and its target window. A release on the pressed menu row or keyboard Enter dispatches the existing title-bar or taskbar action. Up and Down wrap through available rows, Home and End jump to the ends, and Escape or an outside click dismisses the menu. An active primary-button gesture keeps ownership of the pointer. Closing the target retires its menu and damages the old menu area. Menu input stays with the compositor while the popup is open.

Alt+Space uses display navigation code 12, emitted once per Space press while an Alt key is held. Plain Space retains its text and repeat behavior. The command is consumed by Desktop and the surface event wire still accepts only the editor navigation codes. Existing grants, window authority and cooperative close handling apply to menu actions.

The regular QEMU guest uses Alt+Space to minimize the SDK window from the menu. It then opens the minimized window's menu by right-clicking its taskbar button, checks both labels on the framebuffer, and closes the window while it is hidden.
