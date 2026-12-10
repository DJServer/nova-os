# Desktop decision — Window placement at screen edges

Dragging a title bar into either side strip previews one half of the work area. The top strip previews the full work area. A release commits the current preview. Side placement takes precedence in the two top corners. Each strip is one third of the title bar height, rounded down with a one-pixel minimum. The taskbar stays below every placement. On odd-width screens the right half gets the remaining column.

The desktop model owns placement and retains the floating rectangle from the beginning of the drag. The Restore button brings back that rectangle. Pulling the title away brings back the floating size and keeps the grip under the pointer in proportion to its horizontal position. The resize grip is available in the floating state. A title click has no placement preview. Moving away from the edge or closing the dragged window clears the preview and repaints its old bounds.

The outline uses the existing compositor and damage path. The desktop keeps drawing the floating window during the drag. On release, it changes the frame of the same window slot and sends the resulting drawable extent through the existing resize path. The SDK and client buffer contract are unchanged. Notes, input focus and shared surfaces keep their current lifetime.

The QEMU probe drags a live Notes window to the left and right edges, away into the center, and to the top. It compares rendered glyphs at each placement and checks both the preview pixels and the taskbar boundary. Host tests verify the odd-width split, restoration and preview invalidation.
