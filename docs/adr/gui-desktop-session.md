# Desktop decision — Ordinary desktop session and taskbar clock

The regular image starts Desktop as an ordinary session. No window opens at startup: the workspace stays empty until the operator launches an application from Apps or the keyboard launcher. The taskbar shows a button only for open and minimized windows. Buttons pack from the left in window order, so closing a window moves the buttons after it. The launcher lists Notes, Terminal, Files and installed packages, but not the protocol test client.

The prototype layout remains the default of the desktop model and is what the QEMU probe image runs. Its protocol scenarios drive the test client in window 1 and Notes in window 2, and pinned buttons for both windows stay in place when they close. The server selects the session unless it was built with the `desktop-fault-probe` feature. The standalone `run-desktop` mode cannot share buffers and keeps the prototype layout with its text windows.

The server still creates its first surface buffer at startup. Success shows that it may share buffers. In a session it destroys that buffer before it enters the event loop.

The taskbar shows the platform clock as hours and minutes of UTC, for example `09:41 UTC`, left of Settings. NovaOS has no time zone setting yet, so the label names UTC rather than implying local time. The server reads the kernel's calibrated clock while input is idle and reads the RTC at most once per second. It repaints only the clock area when the minute changes. A session reports the first reading as `Desktop: clock HH:MM UTC`; the probe image keeps its exact report list. An unavailable or invalid reading hides the clock. The space is always reserved, so task buttons keep their positions when the time appears.

The regular QEMU guest checks the empty session, the taskbar without task buttons and the clock pixels against the reported time. It then opens Notes from the keyboard launcher as window 1 and runs the window SDK checks with the package in window 2.
