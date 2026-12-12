//! The Desktop file manager. Each window owns its directory, selection and draft.

use alloc::vec::Vec;
use nova_abi::{
    desktop::Rect,
    file_browser::{ACTIONS, Action, Layout, PADDING, ROW_HEIGHT, Selection},
    keyboard::NavigationKey,
    paint::Canvas,
    storage::{data::MAX_ENTRIES, vfs_packages::SYSTEM},
    surface::{Event, Extent, MAX_COMMANDS, RASTER_EXTENT, SurfaceCanvas},
    terminal::{COLUMNS, Input, Transcript},
    text_editor::TextEditor,
    vfs::{AbsolutePath, DATA, Path},
    widgets::{self, ButtonColors, ButtonState, CELL_WIDTH, FieldColors, Pointer, TextField},
};
use nova_user::{
    vfs::{self, Error, Handle, MAX_NAME, MAX_WRITE, READ, TRAVERSE, WRITE},
    window::{self, Application, ClipboardError},
};

const BACKGROUND: u32 = 0x10_18_24;
/// The Escape byte a session's Desktop forwards to the focused window.
const ESCAPE: u8 = nova_abi::display::ESCAPE;
const PANEL: u32 = 0x20_30_40;
const SELECTED: u32 = 0x35_61_69;
const TEXT: u32 = 0xe6_ec_f2;
const MUTED: u32 = 0xad_be_d2;
const ACCENT: u32 = 0x64_e8_bc;
const BUTTON_COLORS: ButtonColors = ButtonColors {
    disabled_fill: PANEL,
    idle_fill: 0x32_44_58,
    hover_fill: 0x50_69_7f,
    pressed_fill: 0x22_5b_58,
    text: TEXT,
    disabled_text: MUTED,
};
const FIELD_COLORS: FieldColors = FieldColors {
    fill: PANEL,
    text: TEXT,
    caret: ACCENT,
};
const PREVIEW_BYTES: usize = 2048;
const PREVIEW_ROWS: usize = 40;
const _: () = assert!(PREVIEW_ROWS * COLUMNS.div_ceil(4) + 80 < MAX_COMMANDS);
/// The most character cells the editor holds.
const EDITOR_BYTES: usize = 8192;
/// Undo and redo records: enough to undo replacing the whole text.
const JOURNAL_BYTES: usize = 3 * EDITOR_BYTES;
/// Lines or rows one wheel notch scrolls.
const WHEEL_LINES: isize = 3;
/// The largest file the editor opens: UTF-8 takes up to two bytes a cell.
const FILE_BYTES: usize = 2 * EDITOR_BYTES;
/// Rows and columns the editor paints, within the surface's command budget.
const EDITOR_ROWS: usize = 32;
const EDITOR_COLUMNS: usize = 120;
// Each row may also paint one selection rectangle.
const _: () = assert!(EDITOR_ROWS * (EDITOR_COLUMNS.div_ceil(4) + 1) + 80 < MAX_COMMANDS);
/// Suffix of the sibling file a save writes before replacing the original.
const SAVE_SUFFIX: &str = ".saving";

#[inline(never)]
pub fn run() -> u64 {
    #[cfg(feature = "desktop-fault-probe")]
    if !verify_vfs_scope()
        || !verify_user_buffers()
        || !verify_deep_stack()
        || !verify_large_transfers()
    {
        return 2;
    }
    let mut buffer = Vec::new();
    let mut text = Vec::new();
    let mut journal = Vec::new();
    if buffer.try_reserve_exact(PREVIEW_BYTES).is_err()
        || text.try_reserve_exact(EDITOR_BYTES).is_err()
        || journal.try_reserve_exact(JOURNAL_BYTES).is_err()
    {
        return 1;
    }
    buffer.resize(PREVIEW_BYTES, 0);
    text.resize(EDITOR_BYTES, 0);
    journal.resize(JOURNAL_BYTES, 0);
    let Some(mut files) = new_files(&mut buffer, &mut text, &mut journal) else {
        return 1;
    };
    window::run(&mut files[0])
}

/// Build the window state on the heap: the event loop runs on a one-page
/// user stack, which the deepest VFS actions nearly fill.
#[inline(never)]
fn new_files<'a>(
    preview: &'a mut [u8],
    text: &'a mut [u8],
    journal: &'a mut [u8],
) -> Option<Vec<Files<'a>>> {
    // Fallible allocation, as for the preview and editor buffers.
    let mut holder = Vec::new();
    holder.try_reserve_exact(1).ok()?;
    holder.push(Files {
        path: AbsolutePath::default(),
        entries: Vec::new(),
        selection: Selection::default(),
        view: View::Directory,
        draft: Input::default(),
        status: b"",
        preview: Transcript::new(preview),
        preview_path: AbsolutePath::default(),
        preview_first: 0,
        editor: TextEditor::with_history(text, journal),
        discard_armed: false,
        delete_armed: None,
        dragging: false,
        extent: RASTER_EXTENT,
        pointer: Pointer::default(),
        focused: false,
    });
    let files = &mut holder[0];
    let data = files.path.child(DATA).expect("data mount name is valid");
    if files.browse(data).is_err()
        && let Err(error) = files.browse(AbsolutePath::default())
    {
        files.status = message(error);
    }
    Some(holder)
}

#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn verify_vfs_scope() -> bool {
    use core::fmt::Write;

    // These paths are absent on the disposable test volume. Even an
    // unexpectedly admitted operation leaves its contents intact. Files may
    // write and remove outside the package store, so an absent path there
    // is not found rather than denied.
    const ABSENT: &str = "/data/files-permission-probe";
    const STORE: &str = "/data/system/files-permission-probe";
    let results = [
        Handle::open(STORE, vfs::WRITE).map(drop),
        vfs::remove(STORE),
        vfs::rename(ABSENT, "/data/missing-folder/probe"),
        Handle::open(ABSENT, vfs::WRITE).map(drop),
        vfs::remove(ABSENT),
    ];
    let expected = [
        Err(Error::Denied),
        Err(Error::Denied),
        Err(Error::Denied),
        Err(Error::NotFound),
        Err(Error::NotFound),
    ];
    if results == expected {
        let _ = writeln!(
            nova_user::console::Console,
            "Files: package store writes and cross-directory rename denied."
        );
        true
    } else {
        let _ = writeln!(
            nova_user::console::Console,
            "Files VFS scope: unexpected {results:?}"
        );
        false
    }
}

/// One call writes and reads back `MAX_WRITE` bytes, and the kernel refuses
/// a read one byte longer than `MAX_READ` (docs/adr/kernel-vfs-transfer.md).
#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn verify_large_transfers() -> bool {
    use core::fmt::Write;
    use nova_abi::{user::TASK_BAD_ARGUMENT, vfs::MAX_READ};

    const PATH: &str = "/data/transfer-probe";
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(2 * MAX_WRITE + 1).is_err() {
        return false;
    }
    bytes.extend((0..MAX_WRITE).map(|index| (index / 7) as u8 ^ index as u8));
    bytes.resize(2 * MAX_WRITE + 1, 0);
    let (written, back) = bytes.split_at_mut(MAX_WRITE);
    let outcome = (|| {
        vfs::create_file(PATH)?;
        let stored = Handle::open(PATH, WRITE)?.write(written)?;
        let mut file = Handle::open(PATH, READ)?;
        let refused = file.read_raw(back.as_mut_ptr() as u64, MAX_READ + 1);
        let read = file.read(back)?;
        let end = file.read(back)?;
        Ok::<_, Error>((stored, refused, read, end))
    })();
    let removed = vfs::remove(PATH);
    let passed = outcome
        == Ok((
            MAX_WRITE,
            Err(Error::Unexpected(TASK_BAD_ARGUMENT)),
            MAX_READ,
            0,
        ))
        && back[..MAX_READ] == written[..MAX_READ]
        && removed.is_ok();
    if passed {
        let _ = writeln!(
            nova_user::console::Console,
            "Files: {MAX_WRITE} bytes written and read in one call each; a longer read refused."
        );
    } else {
        let _ = writeln!(
            nova_user::console::Console,
            "Files large transfers: unexpected {outcome:?}, remove {removed:?}"
        );
    }
    passed
}

/// The stack `nova_user::stack_size!` requests in `desktop.rs`.
#[cfg(feature = "desktop-fault-probe")]
const DESKTOP_STACK_BYTES: u64 = 64 * 1024;

/// Fill 48 KiB of stack, which faults on the former single stack page
/// (docs/adr/kernel-user-stack.md).
#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn verify_deep_stack() -> bool {
    use core::fmt::Write;

    let mut frame = [0_u8; 48 * 1024];
    for (index, byte) in frame.iter_mut().enumerate() {
        *byte = index as u8;
    }
    let frame = core::hint::black_box(&frame);
    let passed = frame
        .iter()
        .enumerate()
        .all(|(index, &byte)| byte == index as u8);
    let _ = writeln!(
        nova_user::console::Console,
        "Files: 48 KiB of stack {}.",
        if passed { "in use" } else { "corrupted" }
    );
    passed
}

/// The kernel copies VFS data into any buffer this task may store to, and
/// refuses the rest before it moves the file cursor
/// (docs/adr/kernel-user-buffers.md).
#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn verify_user_buffers() -> bool {
    use core::fmt::Write;
    use nova_abi::{
        FRAME_SIZE,
        user::{HEAP_BASE, STACK_TOP, TASK_BAD_ARGUMENT},
    };

    const LENGTH: usize = 256;
    let refused = Err(Error::Unexpected(TASK_BAD_ARGUMENT));
    let mut first = [0; LENGTH];
    let mut heap = Vec::new();
    if heap.try_reserve_exact(2 * FRAME_SIZE as usize).is_err() {
        return false;
    }
    heap.resize(2 * FRAME_SIZE as usize, 0);
    // A heap range that crosses a page boundary.
    let start = FRAME_SIZE as usize - (heap.as_ptr() as usize % FRAME_SIZE as usize) - LENGTH / 2;
    let outcome = (|| {
        let mut file = Handle::open("/boot/desktop.elf", vfs::READ)?;
        let text = verify_user_buffers as *const () as u64;
        let checks = [
            // Code is mapped read-only.
            file.read_raw(text, 4),
            // The last bytes below the stack and the first of it.
            file.read_raw(STACK_TOP - DESKTOP_STACK_BYTES - 4, 8),
            // A kernel address.
            file.read_raw(0xffff_8000_0000_0000, 4),
        ];
        let read = file.read(&mut first)?;
        // Boot files have no seek; a second handle starts at offset zero.
        let crossing =
            Handle::open("/boot/desktop.elf", vfs::READ)?.read(&mut heap[start..start + LENGTH])?;
        Ok::<_, Error>((checks, read, crossing))
    })();
    let heap_address = heap.as_ptr() as u64;
    let passed = matches!(
        outcome,
        Ok((checks, LENGTH, LENGTH)) if checks == [refused; 3]
    ) && first.starts_with(b"\x7fELF")
        && heap[start..start + LENGTH] == first
        && heap_address >= HEAP_BASE;
    if passed {
        let _ = writeln!(
            nova_user::console::Console,
            "Files: heap buffer across a page read; code, guard and kernel buffers refused."
        );
    } else {
        let _ = writeln!(
            nova_user::console::Console,
            "Files user buffers: unexpected {outcome:?} at {heap_address:#x}"
        );
    }
    passed
}

#[derive(Clone, Copy)]
struct Entry {
    name: [u8; MAX_NAME],
    length: usize,
}

impl Entry {
    fn new(name: &str) -> Self {
        let mut bytes = [0; MAX_NAME];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Self {
            name: bytes,
            length: name.len(),
        }
    }

    fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.length]).expect("VFS returned a validated name")
    }
}

fn directory(path: &AbsolutePath) -> Result<Vec<Entry>, Error> {
    let mut handle = Handle::open(path.text(), TRAVERSE)?;
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(MAX_ENTRIES)
        .map_err(|_| Error::Full)?;
    let mut name = [0; MAX_NAME];
    while let Some(name) = handle.next(&mut name)? {
        if entries.len() == MAX_ENTRIES {
            return Err(Error::Full);
        }
        entries.push(Entry::new(name));
    }
    entries.sort_unstable_by(|left, right| left.name().cmp(right.name()));
    Ok(entries)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum View {
    Directory,
    Preview,
    Edit(Action),
    /// The text editor for the previewed file.
    Text,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Click {
    Action(Action),
    Entry(usize),
    Field,
    Save,
    Cancel,
    EditText,
    SaveText,
    CloseText,
    TextArea,
}

struct Files<'a> {
    path: AbsolutePath,
    entries: Vec<Entry>,
    selection: Selection,
    view: View,
    draft: Input,
    status: &'static [u8],
    preview: Transcript<'a>,
    preview_path: AbsolutePath,
    preview_first: usize,
    editor: TextEditor<'a>,
    /// Close was pressed once with unsaved changes.
    discard_armed: bool,
    /// The entry index Delete was pressed on once; a second press removes it.
    delete_armed: Option<usize>,
    extent: Extent,
    pointer: Pointer<Click>,
    focused: bool,
    /// A press in the editor text selects while the pointer moves.
    dragging: bool,
}

impl Files<'_> {
    fn browse(&mut self, path: AbsolutePath) -> Result<(), Error> {
        let entries = directory(&path)?;
        self.path = path;
        self.entries = entries;
        self.selection = Selection::default();
        self.view = View::Directory;
        self.pointer = Pointer::default();
        self.status = b"";
        self.delete_armed = None;
        Ok(())
    }

    fn open_selected(&mut self) -> Result<(), Error> {
        let selected = self.selected().ok_or(Error::NotFound)?;
        let target = self.path.child(selected.name()).ok_or(Error::InvalidPath)?;
        match self.browse(target.clone()) {
            Err(Error::NotDirectory) => self.open_preview(target),
            result => result,
        }
    }

    #[inline(never)]
    fn open_preview(&mut self, path: AbsolutePath) -> Result<(), Error> {
        let mut handle = Handle::open(path.text(), READ)?;
        // One byte past the preview tells whether the file is longer.
        let mut bytes = [0; PREVIEW_BYTES + 1];
        let mut remaining = PREVIEW_BYTES;
        self.preview.clear();
        while remaining != 0 {
            let block = &mut bytes[..remaining];
            let count = handle.read(block)?;
            if count == 0 {
                break;
            }
            self.preview.write(&block[..count]);
            remaining -= count;
        }
        let more = remaining == 0 && handle.read(&mut bytes[..1])? != 0;
        self.status = if more {
            b"Preview limited to 2048 bytes"
        } else {
            b""
        };
        self.preview_path = path;
        self.preview_first = 0;
        self.view = View::Preview;
        Ok(())
    }

    fn selected(&self) -> Option<Entry> {
        self.selection
            .index
            .and_then(|i| self.entries.get(i))
            .copied()
    }

    fn is_writable(&self) -> bool {
        writable(&self.path)
    }

    #[inline(never)]
    fn open_editor(&mut self) -> Result<(), Error> {
        let mut handle = Handle::open(self.preview_path.text(), READ)?;
        // Read straight into the text, one byte past the limit to detect a
        // longer file: a call moves up to MAX_READ bytes.
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(FILE_BYTES + 1)
            .map_err(|_| Error::Full)?;
        bytes.resize(FILE_BYTES + 1, 0);
        let mut length = 0;
        loop {
            let count = handle.read(&mut bytes[length..])?;
            if count == 0 {
                break;
            }
            length += count;
            if length > FILE_BYTES {
                self.status = b"File too large to edit (16 KiB limit)";
                return Ok(());
            }
        }
        bytes.truncate(length);
        let report = self.editor.load(&bytes);
        self.status = if report.converted {
            b"Converted tabs and unsupported characters"
        } else {
            b""
        };
        self.discard_armed = false;
        self.view = View::Text;
        self.sync_viewport();
        Ok(())
    }

    fn sync_viewport(&mut self) {
        let layout = Layout::new(self.extent);
        self.editor.set_viewport(
            layout.rows().min(EDITOR_ROWS),
            layout.columns().min(EDITOR_COLUMNS),
        );
    }

    /// Write the text to a sibling file, then replace the original with it,
    /// so an interrupted save leaves the original or the sibling intact.
    #[inline(never)]
    fn save_text(&mut self) -> Result<(), Error> {
        let target = self.preview_path.clone();
        let name = target.text().rsplit('/').next().unwrap_or("");
        let mut sibling = [0; MAX_NAME];
        let length = name.len() + SAVE_SUFFIX.len();
        if length > MAX_NAME {
            return Err(Error::TooLong);
        }
        sibling[..name.len()].copy_from_slice(name.as_bytes());
        sibling[name.len()..length].copy_from_slice(SAVE_SUFFIX.as_bytes());
        let sibling = core::str::from_utf8(&sibling[..length]).expect("ASCII name");
        let temporary = target
            .resolve("..")
            .and_then(|parent| parent.child(sibling))
            .ok_or(Error::InvalidPath)?;
        match vfs::remove(temporary.text()) {
            Ok(()) | Err(Error::NotFound) => {}
            Err(error) => return Err(error),
        }
        vfs::create_file(temporary.text())?;
        let written = (|| {
            let mut handle = Handle::open(temporary.text(), WRITE)?;
            // The file holds UTF-8: two bytes for each Russian letter.
            let cells = self.editor.text();
            let mut encoded = Vec::new();
            encoded
                .try_reserve_exact(cells.len() * 2)
                .map_err(|_| Error::Full)?;
            encoded.resize(cells.len() * 2, 0);
            let length = nova_abi::text::encode_all(cells, &mut encoded);
            let mut rest = &encoded[..length];
            while !rest.is_empty() {
                let count = handle.write(&rest[..rest.len().min(MAX_WRITE)])?;
                if count == 0 {
                    return Err(Error::Full);
                }
                rest = &rest[count..];
            }
            Ok(())
        })();
        if let Err(error) = written.and_then(|()| vfs::remove(target.text())) {
            let _ = vfs::remove(temporary.text());
            return Err(error);
        }
        vfs::rename(temporary.text(), target.text())?;
        self.editor.mark_saved();
        self.discard_armed = false;
        self.status = b"Saved";
        Ok(())
    }

    #[inline(never)]
    fn close_editor(&mut self) -> Result<(), Error> {
        if self.editor.is_modified() && !self.discard_armed {
            self.discard_armed = true;
            self.status = b"Unsaved. Close again to discard";
            return Ok(());
        }
        let path = self.preview_path.clone();
        self.open_preview(path)
    }

    fn enabled(&self, action: Action) -> bool {
        match (self.view, action) {
            (View::Preview | View::Text, Action::Up) => true,
            (View::Directory, Action::Up) => self.path.text() != "/",
            (View::Directory, Action::Open) => self.selected().is_some(),
            (View::Directory, Action::NewFile | Action::NewFolder) => self.is_writable(),
            (View::Directory, Action::Rename | Action::Delete) => {
                self.is_writable()
                    && self
                        .selected()
                        .is_some_and(|entry| self.path.text() != "/data" || entry.name() != SYSTEM)
            }
            _ => false,
        }
    }

    fn action(&mut self, action: Action) -> Result<(), Error> {
        if !self.enabled(action) {
            return Ok(());
        }
        if action != Action::Delete {
            self.delete_armed = None;
        }
        match action {
            Action::Up if self.view == View::Preview => {
                self.view = View::Directory;
                self.status = b"";
            }
            Action::Up => self.browse(self.path.resolve("..").expect("parent path is valid"))?,
            Action::Open => self.open_selected()?,
            Action::Delete => self.delete()?,
            Action::NewFile | Action::NewFolder | Action::Rename => {
                self.draft.clear();
                if action == Action::Rename
                    && let Some(entry) = self.selected()
                {
                    for &byte in entry.name().as_bytes() {
                        self.draft.key(byte);
                    }
                }
                self.view = View::Edit(action);
                self.status = b"";
            }
        }
        Ok(())
    }

    /// Remove the selected entry on the second Delete for the same entry.
    /// Folders must be empty: the VFS refuses the rest.
    #[inline(never)]
    fn delete(&mut self) -> Result<(), Error> {
        let index = self.selection.index.ok_or(Error::NotFound)?;
        if self.delete_armed != Some(index) {
            self.delete_armed = Some(index);
            self.status = b"Press Delete again to remove it";
            return Ok(());
        }
        self.delete_armed = None;
        let entry = self.selected().ok_or(Error::NotFound)?;
        let target = self.path.child(entry.name()).ok_or(Error::InvalidPath)?;
        vfs::remove(target.text())?;
        match directory(&self.path) {
            Ok(entries) => {
                self.entries = entries;
                if self.entries.is_empty() {
                    self.selection = Selection::default();
                } else {
                    self.selection.choose(
                        index.min(self.entries.len() - 1),
                        self.entries.len(),
                        Layout::new(self.extent).rows(),
                    );
                }
                self.status = b"Deleted";
            }
            Err(_) => {
                self.entries.clear();
                self.selection = Selection::default();
                self.status = b"Deleted. Open this folder again to refresh."
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn save(&mut self, action: Action) -> Result<(), Error> {
        // File names are ASCII.
        let name = Some(self.draft.text())
            .filter(|name| name.is_ascii())
            .and_then(|name| core::str::from_utf8(name).ok())
            .ok_or(Error::InvalidPath)?;
        let target = self.path.child(name).ok_or(Error::InvalidPath)?;
        let status: &'static [u8] = match action {
            Action::NewFile => {
                vfs::create_file(target.text())?;
                b"File created"
            }
            Action::NewFolder => {
                vfs::create_directory(target.text())?;
                b"Folder created"
            }
            Action::Rename => {
                let entry = self.selected().ok_or(Error::NotFound)?;
                let source = self.path.child(entry.name()).ok_or(Error::InvalidPath)?;
                vfs::rename(source.text(), target.text())?;
                b"Renamed"
            }
            _ => return Ok(()),
        };
        self.view = View::Directory;
        match directory(&self.path) {
            Ok(entries) => {
                self.entries = entries;
                let index = self
                    .entries
                    .iter()
                    .position(|entry| entry.name() == name)
                    .unwrap_or(0);
                self.selection
                    .choose(index, self.entries.len(), Layout::new(self.extent).rows());
                self.status = status;
            }
            Err(_) => {
                self.entries.clear();
                self.selection = Selection::default();
                self.status = b"Saved. Open this folder again to refresh."
            }
        }
        Ok(())
    }

    fn hit(&self, x: usize, y: usize) -> Option<Click> {
        let layout = Layout::new(self.extent);
        if matches!(self.view, View::Edit(_)) {
            if layout.field.contains(x, y) {
                return Some(Click::Field);
            }
            if layout.save.contains(x, y) {
                return Some(Click::Save);
            }
            return layout.cancel.contains(x, y).then_some(Click::Cancel);
        }
        if self.view == View::Text {
            if layout.save_text.contains(x, y) {
                return Some(Click::SaveText);
            }
            if layout.close_text.contains(x, y) {
                return Some(Click::CloseText);
            }
            return layout.list.contains(x, y).then_some(Click::TextArea);
        }
        if self.view == View::Preview {
            if writable(&self.preview_path) && layout.edit.contains(x, y) {
                return Some(Click::EditText);
            }
            return layout
                .back
                .contains(x, y)
                .then_some(Click::Action(Action::Up));
        }
        if let Some(action) = ACTIONS
            .into_iter()
            .find(|&action| self.enabled(action) && layout.button(action).contains(x, y))
        {
            return Some(Click::Action(action));
        }
        if self.view == View::Directory {
            let row = layout.row_at(x, y)?;
            return self
                .selection
                .visible_index(row, self.entries.len())
                .map(Click::Entry);
        }
        None
    }

    // Keep each action's frame out of the event handler on the one-page
    // user stack.
    #[inline(never)]
    fn click(&mut self, click: Click, x: usize) -> Result<(), Error> {
        match click {
            Click::Action(action) => self.action(action),
            Click::Field => {
                let position =
                    TextField::new(Layout::new(self.extent).field, &self.draft).position(x);
                self.draft.place_caret(position);
                Ok(())
            }
            Click::Save => {
                if let View::Edit(action) = self.view {
                    self.save(action)?;
                }
                Ok(())
            }
            Click::Cancel => {
                self.view = View::Directory;
                self.status = b"";
                Ok(())
            }
            Click::EditText => self.open_editor(),
            Click::SaveText => self.save_text(),
            Click::CloseText => self.close_editor(),
            Click::TextArea => Ok(()),
            Click::Entry(index) => {
                self.selection
                    .choose(index, self.entries.len(), Layout::new(self.extent).rows());
                self.status = b"";
                if self.delete_armed != Some(index) {
                    self.delete_armed = None;
                }
                Ok(())
            }
        }
    }

    fn paint_button(
        &self,
        canvas: &mut SurfaceCanvas<'_>,
        bounds: Rect,
        label: &[u8],
        target: Click,
        enabled: bool,
    ) {
        widgets::button(
            canvas,
            bounds,
            label,
            self.pointer.button_state(target, enabled),
            &BUTTON_COLORS,
        );
    }

    fn navigation(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;
        if matches!(self.view, View::Edit(_)) {
            return self.draft.navigate(key);
        }
        if self.view == View::Text {
            let changed = self.editor.navigation_key(key);
            if changed {
                self.after_edit();
            }
            return changed;
        }
        let layout = Layout::new(self.extent);
        if self.view == View::Preview {
            let maximum = self
                .preview
                .rows(columns(layout.list))
                .count()
                .saturating_sub(layout.rows().min(PREVIEW_ROWS));
            let next = match key {
                Up => self.preview_first.saturating_sub(1),
                Down => (self.preview_first + 1).min(maximum),
                Home => 0,
                End => maximum,
                _ => return false,
            };
            return core::mem::replace(&mut self.preview_first, next) != next;
        }
        let selected = self.selection.index;
        let next = match key {
            Up => selected.unwrap_or(0).saturating_sub(1),
            Down => selected.map_or(0, |index| index + 1),
            Home => 0,
            End => self.entries.len().saturating_sub(1),
            _ => return false,
        };
        self.selection
            .choose(next, self.entries.len(), layout.rows());
        self.disarm_delete();
        self.selection.index != selected
    }

    /// A selection change cancels a pending Delete.
    fn disarm_delete(&mut self) {
        if self.delete_armed.take().is_some() {
            self.status = b"";
        }
    }

    /// Ctrl+C, or Ctrl+X with `cut`: put the selection on the clipboard as
    /// UTF-8.
    #[inline(never)]
    fn copy_selection(&mut self, cut: bool) -> bool {
        let cells = self.editor.selected();
        if cells.is_empty() {
            self.status = b"Nothing is selected";
            return true;
        }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(cells.len() * 2).is_err() {
            self.status = b"Out of memory";
            return true;
        }
        bytes.resize(cells.len() * 2, 0);
        let length = nova_abi::text::encode_all(cells, &mut bytes);
        self.status = match window::copy(&bytes[..length]) {
            Ok(()) if cut => {
                self.editor.delete_selection();
                self.after_edit();
                b"Cut to the clipboard"
            }
            Ok(()) => b"Copied to the clipboard",
            Err(error) => clipboard_message(error),
        };
        true
    }

    /// Ctrl+V: insert the clipboard's text in place of the selection.
    #[inline(never)]
    fn paste_text(&mut self) -> bool {
        let Some(bytes) = self.clipboard() else {
            return true;
        };
        let report = self.editor.paste(&bytes);
        self.after_edit();
        if report.truncated {
            self.status = b"The editor is full (8 KiB limit)";
        }
        true
    }

    /// Paste the clipboard's first line into a name, as printable ASCII.
    fn paste_name(&mut self) -> bool {
        let Some(bytes) = self.clipboard() else {
            return true;
        };
        self.status = b"";
        for &byte in bytes
            .iter()
            .take_while(|&&byte| byte != b'\n' && byte != b'\r')
        {
            if (b' '..=b'~').contains(&byte) {
                if self.draft.text().len() >= MAX_NAME {
                    self.status = b"Name is too long";
                    break;
                }
                self.draft.key(byte);
            }
        }
        true
    }

    /// The clipboard's text, or `None` with a status message.
    fn clipboard(&mut self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let result = window::paste(|chunk| {
            let room = bytes.try_reserve(chunk.len()).is_ok();
            if room {
                bytes.extend_from_slice(chunk);
            }
            room
        });
        match result {
            Ok(()) if bytes.is_empty() => {
                self.status = b"The clipboard is empty";
                None
            }
            Ok(()) => Some(bytes),
            Err(error) => {
                self.status = clipboard_message(error);
                None
            }
        }
    }

    /// Undo the last edit, or redo the last undone one.
    fn undo(&mut self, redo: bool) -> bool {
        let changed = if redo {
            self.editor.redo()
        } else {
            self.editor.undo()
        };
        if changed {
            self.after_edit();
        } else {
            self.status = if redo {
                b"Nothing to redo"
            } else {
                b"Nothing to undo"
            };
        }
        true
    }

    /// Scroll the list, the preview or the text by wheel notches.
    fn wheel(&mut self, delta: i8) -> bool {
        let lines = isize::from(delta) * WHEEL_LINES;
        let layout = Layout::new(self.extent);
        let (first, maximum) = match self.view {
            View::Text => return self.editor.scroll_lines(lines),
            View::Preview => (
                &mut self.preview_first,
                self.preview
                    .rows(columns(layout.list))
                    .count()
                    .saturating_sub(layout.rows().min(PREVIEW_ROWS)),
            ),
            View::Directory | View::Edit(_) => (
                &mut self.selection.first,
                self.entries.len().saturating_sub(layout.rows()),
            ),
        };
        let next = first.saturating_add_signed(lines).min(maximum);
        core::mem::replace(first, next) != next
    }

    fn after_edit(&mut self) {
        self.discard_armed = false;
        self.status = b"";
    }

    fn paint_text(&self, canvas: &mut SurfaceCanvas<'_>, layout: &Layout) {
        self.paint_button(canvas, layout.save_text, b"SAVE", Click::SaveText, true);
        self.paint_button(canvas, layout.close_text, b"CLOSE", Click::CloseText, true);
        let area = layout.list;
        canvas.fill_rect(area.x, area.y, area.width, area.height, PANEL);
        for index in 0..layout.rows().min(EDITOR_ROWS) {
            if let Some((from, to)) = self.editor.selection_in_view(index) {
                canvas.fill_rect(
                    area.x + 1 + from * CELL_WIDTH,
                    area.y + index * ROW_HEIGHT,
                    (to - from) * CELL_WIDTH,
                    ROW_HEIGHT,
                    SELECTED,
                );
            }
        }
        for (index, row) in self.editor.visible_rows().enumerate() {
            canvas.text(area.x + 1, area.y + index * ROW_HEIGHT + 2, TEXT, row);
        }
        if self.focused
            && let Some((row, column)) = self.editor.caret_in_view()
        {
            canvas.fill_rect(
                area.x + column * CELL_WIDTH,
                area.y + row * ROW_HEIGHT + 1,
                1,
                ROW_HEIGHT - 1,
                ACCENT,
            );
        }
    }

    /// The footer text of the editor: a message, or the caret position.
    fn text_status<'b>(&self, buffer: &'b mut [u8; 48]) -> &'b [u8] {
        use core::fmt::Write;
        struct Cursor<'c>(&'c mut [u8], usize);
        impl Write for Cursor<'_> {
            fn write_str(&mut self, text: &str) -> core::fmt::Result {
                let end = (self.1 + text.len()).min(self.0.len());
                self.0[self.1..end].copy_from_slice(&text.as_bytes()[..end - self.1]);
                self.1 = end;
                Ok(())
            }
        }
        let (line, column) = self.editor.caret();
        let mut cursor = Cursor(buffer, 0);
        let _ = write!(cursor, "Ln {}, Col {}", line + 1, column + 1);
        let selected = self.editor.selected().len();
        if selected != 0 {
            let _ = write!(cursor, "  {selected} selected");
        }
        let _ = write!(
            cursor,
            "{}",
            if self.editor.is_modified() {
                "  Modified"
            } else {
                ""
            }
        );
        let length = cursor.1;
        &buffer[..length]
    }

    fn paint_list(&self, canvas: &mut SurfaceCanvas<'_>, layout: &Layout) {
        for (row, entry) in self
            .entries
            .iter()
            .enumerate()
            .skip(self.selection.first)
            .take(layout.rows())
        {
            let y = layout.list.y + (row - self.selection.first) * ROW_HEIGHT;
            let fill = if Some(row) == self.selection.index {
                Some(SELECTED)
            } else if self.pointer.button_state(Click::Entry(row), true) != ButtonState::Idle {
                Some(PANEL)
            } else {
                None
            };
            if let Some(fill) = fill {
                canvas.fill_rect(layout.list.x, y, layout.list.width, ROW_HEIGHT, fill);
            }
            widgets::label(
                canvas,
                Rect::new(layout.list.x, y + 2, layout.list.width, 7),
                TEXT,
                entry.name().as_bytes(),
            );
        }
        if self.entries.is_empty() {
            widgets::label(canvas, layout.list, MUTED, b"Empty folder");
        }
    }

    fn paint_edit(&self, canvas: &mut SurfaceCanvas<'_>, layout: &Layout, action: Action) {
        let label = match action {
            Action::Rename => b"Rename".as_slice(),
            Action::NewFile => b"New file",
            Action::NewFolder => b"New folder",
            _ => b"Name",
        };
        widgets::label(
            canvas,
            Rect::new(layout.field.x, 16, layout.field.width, 9),
            ACCENT,
            label,
        );
        TextField::new(layout.field, &self.draft).paint(canvas, self.focused, &FIELD_COLORS);
        self.paint_button(canvas, layout.save, b"SAVE", Click::Save, true);
        self.paint_button(canvas, layout.cancel, b"CANCEL", Click::Cancel, true);
    }
}

impl Application for Files<'_> {
    fn event(&mut self, event: Event) -> bool {
        let previous_view = self.view;
        let result = match event {
            Event::Focus(focused) => {
                let updated = core::mem::replace(&mut self.focused, focused) != focused;
                return updated | self.pointer.event(event, |_, _| None).changed;
            }
            Event::Press { x, y } if self.view == View::Text => {
                let layout = Layout::new(self.extent);
                let mut pointer = self.pointer;
                let update = pointer.event(event, |x, y| self.hit(x, y));
                self.pointer = pointer;
                if let Some((row, column)) = layout.cell_at(x.into(), y.into()) {
                    self.editor.place(row, column);
                    self.dragging = true;
                    return true;
                }
                return update.changed;
            }
            Event::Move { x, y } if self.dragging && self.view == View::Text => {
                let (row, column) = layout_cell_near(&Layout::new(self.extent), x.into(), y.into());
                return self.editor.select_to(row, column);
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'a') => {
                return self.editor.select_all();
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'c') => {
                return self.copy_selection(false);
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'x') => {
                return self.copy_selection(true);
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'v') => {
                return self.paste_text();
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b's') => self.save_text(),
            Event::Navigation(NavigationKey::Copy) if self.view == View::Text => {
                return self.copy_selection(false);
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'z') => {
                return self.undo(false);
            }
            Event::Key(byte) if self.view == View::Text && byte == ctrl(b'y') => {
                return self.undo(true);
            }
            Event::Navigation(NavigationKey::Redo) if self.view == View::Text => {
                return self.undo(true);
            }
            Event::Wheel { delta, .. } => return self.wheel(delta),
            Event::Navigation(NavigationKey::Cut) if self.view == View::Text => {
                return self.copy_selection(true);
            }
            Event::Navigation(NavigationKey::Paste) if self.view == View::Text => {
                return self.paste_text();
            }
            Event::Key(byte) if matches!(self.view, View::Edit(_)) && byte == ctrl(b'v') => {
                return self.paste_name();
            }
            Event::Navigation(NavigationKey::Paste) if matches!(self.view, View::Edit(_)) => {
                return self.paste_name();
            }
            Event::Key(ESCAPE) => match self.view {
                View::Directory => return false,
                View::Preview => self.action(Action::Up),
                View::Edit(_) => self.click(Click::Cancel, 0),
                View::Text => self.close_editor(),
            },
            Event::Key(byte) if self.view == View::Text => {
                let changed = self.editor.key(byte);
                if changed {
                    self.after_edit();
                } else if self.editor.text().len() == self.editor.capacity() {
                    self.status = b"The editor is full (8 KiB limit)";
                    return true;
                }
                return changed;
            }
            Event::Hover { .. }
            | Event::Leave
            | Event::Move { .. }
            | Event::Press { .. }
            | Event::Release { .. } => {
                if matches!(event, Event::Release { .. }) {
                    self.dragging = false;
                }
                let mut pointer = self.pointer;
                let update = pointer.event(event, |x, y| self.hit(x, y));
                self.pointer = pointer;
                match (event, update.activated) {
                    (Event::Release { x, .. }, Some(click)) => self.click(click, x.into()),
                    _ => return update.changed,
                }
            }
            Event::Key(b'\r' | b'\n') => match self.view {
                View::Directory => self.action(Action::Open),
                View::Preview => self.action(Action::Up),
                View::Edit(action) => self.save(action),
                View::Text => unreachable!("the editor takes Enter"),
            },
            Event::Key(byte) if matches!(self.view, View::Edit(_)) => {
                if (b' '..=b'~').contains(&byte) && self.draft.text().len() >= MAX_NAME {
                    self.status = b"Name is too long";
                    return true;
                }
                let changed = self.draft.key(byte);
                if changed {
                    self.status = b"";
                }
                return changed;
            }
            Event::Navigation(NavigationKey::Delete) if self.view == View::Directory => {
                self.action(Action::Delete)
            }
            Event::Navigation(key) => return self.navigation(key),
            _ => return false,
        };
        if let Err(error) = result {
            self.status = message(error);
        }
        if self.view != previous_view {
            self.pointer = Pointer::default();
        }
        true
    }

    fn resize(&mut self, extent: Extent) {
        self.extent = extent;
        self.pointer = Pointer::default();
        self.preview_first = 0;
        self.selection
            .reveal(self.entries.len(), Layout::new(extent).rows());
        self.sync_viewport();
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let layout = Layout::new(self.extent);
        let (width, height) = self.extent.size();
        canvas.fill_rect(0, 0, width, height, BACKGROUND);
        let path = if matches!(self.view, View::Preview | View::Text) {
            &self.preview_path
        } else {
            &self.path
        };
        widgets::label(
            canvas,
            Rect::new(PADDING, 4, width.saturating_sub(2 * PADDING), 7),
            ACCENT,
            path.text().as_bytes(),
        );
        match self.view {
            View::Edit(action) => self.paint_edit(canvas, &layout, action),
            View::Directory => {
                for action in ACTIONS {
                    self.paint_button(
                        canvas,
                        layout.button(action),
                        action.label(),
                        Click::Action(action),
                        self.enabled(action),
                    );
                }
                self.paint_list(canvas, &layout);
            }
            View::Text => self.paint_text(canvas, &layout),
            View::Preview => {
                self.paint_button(
                    canvas,
                    layout.back,
                    b"BACK",
                    Click::Action(Action::Up),
                    true,
                );
                if writable(&self.preview_path) {
                    self.paint_button(canvas, layout.edit, b"EDIT", Click::EditText, true);
                }
                for (index, row) in self
                    .preview
                    .rows(columns(layout.list))
                    .skip(self.preview_first)
                    .take(layout.rows().min(PREVIEW_ROWS))
                    .enumerate()
                {
                    canvas.text(
                        layout.list.x,
                        layout.list.y + index * ROW_HEIGHT + 2,
                        TEXT,
                        row.text(),
                    );
                }
            }
        }
        let mut position = [0; 48];
        let status = if self.view == View::Text && self.status.is_empty() {
            self.text_status(&mut position)
        } else {
            self.status
        };
        if !status.is_empty() {
            let footer = layout.footer;
            canvas.fill_rect(footer.x, footer.y, footer.width, footer.height, PANEL);
            widgets::label(
                canvas,
                Rect::new(
                    footer.x + 2,
                    footer.y + 2,
                    footer.width.saturating_sub(4),
                    7,
                ),
                TEXT,
                status,
            );
        }
    }
}

/// Whether Files may change entries at `path`: below `/data`, outside the
/// package store.
const fn ctrl(letter: u8) -> u8 {
    letter & 0x1f
}

/// The editor cell nearest a pointer position, for a drag that leaves the
/// text area.
fn layout_cell_near(layout: &Layout, x: usize, y: usize) -> (usize, usize) {
    let area = layout.list;
    let row = (y.saturating_sub(area.y) / ROW_HEIGHT).min(layout.rows().saturating_sub(1));
    let column = (x.saturating_sub(area.x) + CELL_WIDTH / 2) / CELL_WIDTH;
    (row, column)
}

fn clipboard_message(error: ClipboardError) -> &'static [u8] {
    match error {
        ClipboardError::Denied => b"The clipboard is unavailable",
        ClipboardError::TooLarge => b"Too much text for the clipboard (16 KiB)",
        ClipboardError::Failed => b"The clipboard did not answer",
    }
}

fn writable(path: &AbsolutePath) -> bool {
    Path::parse(path.text())
        .ok()
        .and_then(|path| path.relative_to(DATA))
        .is_some_and(|relative| relative.split('/').next() != Some(SYSTEM))
}

fn columns(rect: Rect) -> usize {
    (rect.width / CELL_WIDTH).min(COLUMNS)
}

fn message(error: Error) -> &'static [u8] {
    match error {
        Error::InvalidPath => b"Invalid name or path",
        Error::Exists => b"Name already exists",
        Error::NotFound => b"File or folder not found",
        Error::NotDirectory => b"Not a folder",
        Error::IsDirectory => b"File required",
        Error::Denied | Error::ReadOnly => b"This location is read only",
        Error::Full => b"No room for another entry",
        Error::TooLong => b"Name too long to save safely",
        Error::OverQuota => b"Disk quota exceeded",
        Error::NotEmpty => b"Folder is not empty",
        _ => b"VFS operation failed",
    }
}
