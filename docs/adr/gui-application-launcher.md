# Desktop decision — Launcher and reusable windows

The Apps button opens a menu for Demo and Notes. Notes is available when the desktop can launch the bundled `notes.elf`. The standalone desktop offers Demo and keeps its text in process. The menu owns pointer and keyboard input while open. Escape or an outside click dismisses it and returns input to the desktop. Selecting an app uses the lowest free window slot and focuses the new window. Launching Notes again gives it a separate task, surface and note.

Three windows can coexist in the preview. Minimized windows keep their slots and remain on the taskbar. At capacity, the menu disables launch entries and shows its limit. The two startup positions keep their original app shortcuts when empty. The third position appears in the taskbar while it has a window. Closing any window frees its position for either app.

The kernel Desktop program can use the three fixed child records that already exist alongside its parent. Other programs keep their existing child limits. Launch initializes a new buffer before granting it to the child. Closing uses the existing desktop-child cancellation and buffer destruction operations. The server rolls back its window and any allocated client resources if launch fails. The window and surface protocols keep their existing dimensions and event formats.

The compositor keeps its session state in a fallible allocation on its existing task heap. Its initialization frame unwinds before it starts painting and handling input, which keeps the one-page user stack within its existing budget.

The launcher offers bundled apps. Package-backed app registration and surfaces that change size with a window are separate work.
