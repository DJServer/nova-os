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
    vfs::{AbsolutePath, DATA, Path},
};
use nova_user::{
    vfs::{self, Error, Handle, MAX_NAME, MAX_READ, READ, TRAVERSE},
    window::{self, Application},
};

const BACKGROUND: u32 = 0x10_18_24;
const PANEL: u32 = 0x20_30_40;
const SELECTED: u32 = 0x35_61_69;
const BUTTON: u32 = 0x32_44_58;
const TEXT: u32 = 0xe6_ec_f2;
const MUTED: u32 = 0xad_be_d2;
const ACCENT: u32 = 0x64_e8_bc;
const PREVIEW_BYTES: usize = 2048;
const PREVIEW_ROWS: usize = 40;
const _: () = assert!(PREVIEW_ROWS * COLUMNS.div_ceil(4) + 80 < MAX_COMMANDS);

#[inline(never)]
pub fn run() -> u64 {
    #[cfg(feature = "desktop-fault-probe")]
    if !verify_vfs_scope() {
        return 2;
    }
    let mut buffer = Vec::new();
    if buffer.try_reserve_exact(PREVIEW_BYTES).is_err() {
        return 1;
    }
    buffer.resize(PREVIEW_BYTES, 0);
    let mut files = Files {
        path: AbsolutePath::default(),
        entries: Vec::new(),
        selection: Selection::default(),
        view: View::Directory,
        draft: Input::default(),
        status: b"",
        preview: Transcript::new(&mut buffer),
        preview_path: AbsolutePath::default(),
        preview_first: 0,
        extent: RASTER_EXTENT,
        pressed: None,
        focused: false,
    };
    let data = files.path.child(DATA).expect("data mount name is valid");
    if files.browse(data).is_err()
        && let Err(error) = files.browse(AbsolutePath::default())
    {
        files.status = message(error);
    }
    window::run(&mut files)
}

#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn verify_vfs_scope() -> bool {
    use core::fmt::Write;

    // These paths are absent on the disposable test volume. Even an
    // unexpectedly admitted operation leaves its contents intact.
    const ABSENT: &str = "/data/files-permission-probe";
    let results = [
        Handle::open(ABSENT, vfs::WRITE).map(drop),
        vfs::remove(ABSENT),
        vfs::rename(ABSENT, "/data/missing-folder/probe"),
    ];
    if results == [Err(Error::Denied); 3] {
        let _ = writeln!(
            nova_user::console::Console,
            "Files: write, remove and cross-directory rename denied."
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
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Click {
    Action(Action),
    Entry(usize),
    Save,
    Cancel,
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
    extent: Extent,
    pressed: Option<Click>,
    focused: bool,
}

impl Files<'_> {
    fn browse(&mut self, path: AbsolutePath) -> Result<(), Error> {
        let entries = directory(&path)?;
        self.path = path;
        self.entries = entries;
        self.selection = Selection::default();
        self.view = View::Directory;
        self.status = b"";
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
        let mut bytes = [0; MAX_READ];
        let mut remaining = PREVIEW_BYTES;
        self.preview.clear();
        while remaining != 0 {
            let block = &mut bytes[..remaining.min(MAX_READ)];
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
        Path::parse(self.path.text())
            .ok()
            .and_then(|path| path.relative_to(DATA))
            .is_some_and(|relative| relative.split('/').next() != Some(SYSTEM))
    }

    fn enabled(&self, action: Action) -> bool {
        match (self.view, action) {
            (View::Preview, Action::Up) => true,
            (View::Directory, Action::Up) => self.path.text() != "/",
            (View::Directory, Action::Open) => self.selected().is_some(),
            (View::Directory, Action::NewFile | Action::NewFolder) => self.is_writable(),
            (View::Directory, Action::Rename) => {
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
        match action {
            Action::Up if self.view == View::Preview => {
                self.view = View::Directory;
                self.status = b"";
            }
            Action::Up => self.browse(self.path.resolve("..").expect("parent path is valid"))?,
            Action::Open => self.open_selected()?,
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

    #[inline(never)]
    fn save(&mut self, action: Action) -> Result<(), Error> {
        let name = core::str::from_utf8(self.draft.text()).expect("draft is ASCII");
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
            if layout.save.contains(x, y) {
                return Some(Click::Save);
            }
            return layout.cancel.contains(x, y).then_some(Click::Cancel);
        }
        if self.view == View::Preview {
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

    fn click(&mut self, click: Click) -> Result<(), Error> {
        match click {
            Click::Action(action) => self.action(action),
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
            Click::Entry(index) => {
                self.selection
                    .choose(index, self.entries.len(), Layout::new(self.extent).rows());
                self.status = b"";
                Ok(())
            }
        }
    }

    fn navigation(&mut self, key: NavigationKey) -> bool {
        use NavigationKey::*;
        if matches!(self.view, View::Edit(_)) {
            return self.draft.navigate(key);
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
        self.selection.index != selected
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
            if Some(row) == self.selection.index {
                canvas.fill_rect(layout.list.x, y, layout.list.width, ROW_HEIGHT, SELECTED);
            }
            text(
                canvas,
                Rect::new(layout.list.x, y + 2, layout.list.width, 7),
                TEXT,
                entry.name().as_bytes(),
            );
        }
        if self.entries.is_empty() {
            text(canvas, layout.list, MUTED, b"Empty folder");
        }
    }

    fn paint_edit(&self, canvas: &mut SurfaceCanvas<'_>, layout: &Layout, action: Action) {
        let label = match action {
            Action::Rename => b"Rename".as_slice(),
            Action::NewFile => b"New file",
            Action::NewFolder => b"New folder",
            _ => b"Name",
        };
        text(
            canvas,
            Rect::new(layout.field.x, 16, layout.field.width, 9),
            ACCENT,
            label,
        );
        let field = layout.field;
        canvas.fill_rect(field.x, field.y, field.width, field.height, PANEL);
        let limit = (field.width.saturating_sub(4) / 6).max(1);
        let first = (self.draft.caret() + 1).saturating_sub(limit);
        let visible = &self.draft.text()[first..];
        canvas.text(
            field.x + 2,
            field.y + 2,
            TEXT,
            &visible[..visible.len().min(limit)],
        );
        if self.focused {
            canvas.fill_rect(
                field.x + 2 + (self.draft.caret() - first) * 6,
                field.y + 10,
                5,
                1,
                ACCENT,
            );
        }
        button(canvas, layout.save, b"SAVE", true);
        button(canvas, layout.cancel, b"CANCEL", true);
    }
}

impl Application for Files<'_> {
    fn event(&mut self, event: Event) -> bool {
        let result = match event {
            Event::Focus(focused) => {
                return core::mem::replace(&mut self.focused, focused) != focused;
            }
            Event::Press { x, y } => {
                self.pressed = self.hit(x.into(), y.into());
                return false;
            }
            Event::Release { x, y } => {
                let pressed = self.pressed.take();
                if let Some(click) = pressed
                    && self.hit(x.into(), y.into()) == pressed
                {
                    self.click(click)
                } else {
                    return false;
                }
            }
            Event::Key(b'\r' | b'\n') => match self.view {
                View::Directory => self.action(Action::Open),
                View::Preview => self.action(Action::Up),
                View::Edit(action) => self.save(action),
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
            Event::Navigation(key) => return self.navigation(key),
            _ => return false,
        };
        if let Err(error) = result {
            self.status = message(error);
        }
        true
    }

    fn resize(&mut self, extent: Extent) {
        self.extent = extent;
        self.pressed = None;
        self.preview_first = 0;
        self.selection
            .reveal(self.entries.len(), Layout::new(extent).rows());
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let layout = Layout::new(self.extent);
        let (width, height) = self.extent.size();
        canvas.fill_rect(0, 0, width, height, BACKGROUND);
        let path = if self.view == View::Preview {
            &self.preview_path
        } else {
            &self.path
        };
        text(
            canvas,
            Rect::new(PADDING, 4, width.saturating_sub(2 * PADDING), 7),
            ACCENT,
            path.text().as_bytes(),
        );
        match self.view {
            View::Edit(action) => self.paint_edit(canvas, &layout, action),
            View::Directory => {
                for action in ACTIONS {
                    button(
                        canvas,
                        layout.button(action),
                        action.label(),
                        self.enabled(action),
                    );
                }
                self.paint_list(canvas, &layout);
            }
            View::Preview => {
                button(canvas, layout.back, b"BACK", true);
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
        if !self.status.is_empty() {
            let footer = layout.footer;
            canvas.fill_rect(footer.x, footer.y, footer.width, footer.height, PANEL);
            text(
                canvas,
                Rect::new(
                    footer.x + 2,
                    footer.y + 2,
                    footer.width.saturating_sub(4),
                    7,
                ),
                TEXT,
                self.status,
            );
        }
    }
}

fn columns(rect: Rect) -> usize {
    (rect.width / 6).min(COLUMNS)
}

fn text(canvas: &mut SurfaceCanvas<'_>, rect: Rect, color: u32, label: &[u8]) {
    canvas.text(
        rect.x,
        rect.y,
        color,
        &label[..label.len().min(columns(rect))],
    );
}

fn button(canvas: &mut SurfaceCanvas<'_>, rect: Rect, label: &[u8], enabled: bool) {
    canvas.fill_rect(
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        if enabled { BUTTON } else { PANEL },
    );
    let label_rect = Rect::new(rect.x + 3, rect.y + 2, rect.width.saturating_sub(6), 7);
    text(
        canvas,
        label_rect,
        if enabled { TEXT } else { MUTED },
        label,
    );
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
        _ => b"VFS operation failed",
    }
}
