# Desktop decision — Delete in Files

Files gains a Delete action on the toolbar and the Delete key in a folder. The first press arms the selected entry and asks for a second press. A second press on the same entry removes it through the VFS, refreshes the folder and selects the neighbouring entry. Any other action, a different selection or another folder disarms it. Folders must be empty, because the VFS refuses to remove a folder with entries and Files reports that. The same rule as Rename disables Delete for read-only locations and for the package store folder in `/data`.

The kernel already granted Files removal outside the system subtree for the [text editor](gui-text-editor.md), so this decision adds no authority. A deleted entry is gone: there is no trash, because the VFS has no move across directories for Files and no reserved space for a recycle area. A trash belongs with a later cross-directory move decision.

With six actions the toolbar wraps to a second row in the default window. Layout already supports the wrap, and a maximized window keeps one row.
