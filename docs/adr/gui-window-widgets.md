# Desktop decision — Basic window widgets

The toolkit provides labels, buttons, a single-line text field and an insertion caret over the existing `SurfaceCanvas`. Labels draw complete glyph cells within their bounds. Colors and widget geometry come from the application. The toolkit emits the surface's existing rectangle and text commands and requires no surface protocol or task-control change.

Pointer handling uses an application-defined control identity. The initial press arms the hit control. Release over the same enabled control activates it. Moving to a different control updates the pointer feedback and releasing there cancels the armed action. Losing focus, changing layout or changing the application view clears the old press. Once the compositor captures a press, its ungrabbed-hover Leave can arrive before the captured motion or release. The widget retains the press across that Leave and judges the release by its delivered coordinates.

Files uses the toolkit for its toolbar, directory rows, preview action and filename form. It retains its own VFS validation, enabled states, confirmation and persistence. The single-line field uses the shared bounded ASCII editor and scrolls to keep the caret visible. The click position comes from the displayed viewport. Terminal uses the same insertion position and caret drawing and maps a click through its current wrapped prompt rows. Clicks on terminal output leave the input unchanged.

This is a user-space API for the preview. The window surface protocol, framebuffer ownership, storage permissions and tenant accounting are independent of the widget toolkit.
