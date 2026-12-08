# Desktop decision — Route hover to the visible client

After [the drag protocol](0092-surface-drags.md) and [window resizing](gui-window-resize.md), the compositor can locate a surface pixel using the same geometry for rendering and input. With the primary button released, it hit-tests from the front window to the back and offers hover only to the visible surface under the pointer. Title bars, grips, blank body areas and the background handle their own pointer motion. A primary-button press clears hover and the existing compositor or surface grab takes over until release. Hover leaves the window stack and keyboard focus unchanged.

Protocol 3 uses word 0x4e530003. The four-page surface size, header and ring stay in their existing layout. Event kind 6 carries surface X in bits 23–12 and Y in bits 11–0, like a press. Kind 7 has a zero payload and clears hover when the pointer leaves or a grab begins. The library continues to require matching protocol and size when opening a grant.

Each client keeps only its latest pending hover state in the compositor. On an idle input pass, the compositor queues that state if the client's ring is empty. At most one queued hover update can therefore be waiting while key, focus and drag events continue through their existing path. A newer position or departure replaces unqueued hover state. A slow client can skip intermediate pointer positions and still receive the latest state when it resumes.

The notes client shows a highlight on the row under the pointer and clears it on a leave or press. It repaints only when the hovered row changes. Surface ownership and input capabilities use the existing display and shared-buffer APIs.
