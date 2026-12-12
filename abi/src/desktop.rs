//! State of the framebuffer desktop prototype: windows, cursor and launcher.
//!
//! The model keeps the cursor inside the screen, keeps each window's title
//! bar on screen, raises and focuses the window under a left press, drags a
//! window by its title bar, resizes it at the lower-right grip and routes
//! typed bytes to the focused window. Every
//! update returns the screen rectangle that must be redrawn, and [`render`]
//! repaints such a rectangle on any [`Canvas`]. See ADR 0084 and ADR 0085.

use core::sync::atomic::AtomicU32;

use crate::{
    desktop_apps::{InstalledApps, PackageName},
    desktop_settings::Theme,
    keyboard::{Key, NavigationKey},
    paint::{Canvas, Clip, draw_text},
    pointer::{LEFT, Packet, RIGHT},
    surface::{self, Extent, Frame, Image, PAYLOAD_WORDS, WindowOptions, WindowTitle},
};

/// Maximum simultaneous windows, including minimized windows. Each is a
/// client task in a paged slot (docs/adr/kernel-task-pool.md).
pub const WINDOWS: usize = 8;
/// The labels of demo windows, by index.
const DEMO_LABELS: [&[u8]; WINDOWS] = [
    b"WINDOW 1",
    b"WINDOW 2",
    b"WINDOW 3",
    b"WINDOW 4",
    b"WINDOW 5",
    b"WINDOW 6",
    b"WINDOW 7",
    b"WINDOW 8",
];
/// Startup windows double as pinned shortcuts when closed.
const PINNED: usize = 2;
/// Bytes of text a window keeps.
pub const TEXT: usize = 24;
/// The taskbar clock's format, with digits replaced at runtime.
const CLOCK_TEXT: &[u8; 9] = b"00:00 UTC";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && y >= self.y && x - self.x < self.width && y - self.y < self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The smallest rectangle that covers both.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self::new(x, y, right - x, bottom - y)
    }

    /// The overlap of both, or an empty rectangle.
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        if right <= x || bottom <= y {
            return Self::default();
        }
        Self::new(x, y, right - x, bottom - y)
    }
}

/// Sizes the renderer chooses for one screen.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
    /// Height of a window's title bar.
    pub title: usize,
    /// Size of the box that encloses the cursor image.
    pub cursor: (usize, usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub frame: Rect,
    text: [u8; TEXT],
    length: usize,
    visibility: Visibility,
    application: App,
    restore: Option<RestoreFrame>,
    close: CloseMode,
    title: Option<WindowTitle>,
    geometry_chosen: bool,
}

impl Window {
    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    pub fn application(&self) -> App {
        self.application
    }

    pub fn maximized(&self) -> bool {
        self.restore
            .is_some_and(|restore| restore.placement == Placement::Maximized)
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..self.length]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RestoreFrame {
    frame: Rect,
    placement: Placement,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Placement {
    Left,
    Right,
    Maximized,
}

impl Placement {
    fn action(self) -> WindowAction {
        match self {
            Self::Left => WindowAction::SnappedLeft,
            Self::Right => WindowAction::SnappedRight,
            Self::Maximized => WindowAction::Maximized,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum App {
    Demo,
    Notes,
    Terminal,
    Files,
    Installed(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visibility {
    Visible,
    Minimized,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CloseMode {
    Immediate,
    Cooperative,
    Pending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Minimize,
    Maximize,
    Close,
}

const CONTROLS: [Control; 3] = [Control::Minimize, Control::Maximize, Control::Close];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowAction {
    Minimized,
    Maximized,
    SnappedLeft,
    SnappedRight,
    Restored,
    Closing,
    Closed,
    Opened,
    Activated,
}

impl WindowAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Minimized => "minimized",
            Self::Maximized => "maximized",
            Self::SnappedLeft => "snapped left",
            Self::SnappedRight => "snapped right",
            Self::Restored => "restored",
            Self::Closing => "closing",
            Self::Closed => "closed",
            Self::Opened => "opened",
            Self::Activated => "activated",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Drag {
    window: usize,
    action: DragAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DragAction {
    Move {
        /// Cursor distance from the upper-left corner of the floating frame.
        offset: (usize, usize),
        /// The frame to restore if this drag ends in an edge placement.
        floating: Rect,
        moved: bool,
    },
    /// Cursor distance from the lower-right edge when the drag began.
    Resize { inset: (usize, usize) },
}

/// Where a left press landed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Desktop,
    Title(usize),
    Body(usize),
    Resize(usize),
    Control(usize, Control),
    Taskbar(usize),
    Launcher,
    Launch(App),
    BrowseInstalled,
    LauncherBack,
    LauncherMore,
    DismissLauncher,
    Settings,
    SettingsPanel,
    ChooseTheme(Theme),
    DismissSettings,
    WindowMenuItem(WindowMenuItem),
    DismissWindowMenu,
    /// Leave a session for the boot console.
    ExitDesktop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowMenuItem {
    Restore,
    Minimize,
    ToggleSize,
    Close,
}

#[derive(Clone, Copy)]
struct WindowMenu {
    window: usize,
    selected: Option<usize>,
}

/// What a pointer packet did, for diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Press {
        x: usize,
        y: usize,
        target: Target,
    },
    Release {
        x: usize,
        y: usize,
        /// The window a drag moved and its new corner.
        moved: Option<(usize, usize, usize)>,
    },
    Resized {
        window: usize,
        width: usize,
        height: usize,
    },
    Launcher {
        open: bool,
    },
    InstalledApps {
        page: Option<usize>,
    },
    Settings {
        open: bool,
    },
    WindowMenu {
        window: usize,
        open: bool,
    },
    ChooseTheme(Theme),
    Window {
        window: usize,
        action: WindowAction,
    },
    /// The operator chose to leave the session.
    ExitDesktop,
    /// The wheel turned over a window's body: notches toward the user are
    /// positive. The server sends it to the surface under the pointer
    /// without changing the focus.
    Wheel {
        delta: i8,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Update {
    /// The rectangle to redraw; empty when nothing changed on screen.
    pub damage: Rect,
    pub event: Option<Event>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemeStatus {
    #[default]
    Default,
    Saved,
    SessionOnly,
}

pub struct Desktop {
    geometry: Geometry,
    cursor: (usize, usize),
    windows: [Window; WINDOWS],
    notes_available: bool,
    terminal_available: bool,
    files_available: bool,
    installed: InstalledApps,
    installed_page: Option<usize>,
    launcher_open: bool,
    launcher_selection: Option<Target>,
    settings_open: bool,
    window_menu: Option<WindowMenu>,
    theme: Theme,
    theme_status: ThemeStatus,
    /// Startup windows that keep a taskbar button while closed: two in the
    /// prototype layout, none in a session.
    pinned: usize,
    /// Whether the launcher offers the protocol test client.
    demo_available: bool,
    /// Hours and minutes of UTC that the taskbar clock shows.
    clock: Option<(u8, u8)>,
    /// The keyboard types Russian (docs/adr/gui-cyrillic.md).
    cyrillic: bool,
    /// Window indices from back to front. The front window has focus.
    order: [usize; WINDOWS],
    drag: Option<Drag>,
    armed: Option<Target>,
    buttons: u8,
}

impl Desktop {
    /// Lay out two overlapping windows and center the cursor. Return `None`
    /// when the screen is too small for the layout.
    pub fn new(geometry: Geometry) -> Option<Self> {
        let Geometry {
            width,
            height,
            title,
            cursor,
        } = geometry;
        if width * 3 / 8 < 2 * title
            || height * 3 / 8 <= 2 * title
            || cursor.0 >= width
            || cursor.1 >= height
            || title < 2
        {
            return None;
        }
        Some(Self {
            geometry,
            cursor: (width / 2, height / 2),
            windows: core::array::from_fn(|index| {
                let mut window = Self::new_window(geometry, index, App::Demo);
                if index >= PINNED {
                    window.visibility = Visibility::Closed;
                }
                window
            }),
            notes_available: false,
            terminal_available: false,
            files_available: false,
            installed: InstalledApps::default(),
            installed_page: None,
            launcher_open: false,
            launcher_selection: None,
            settings_open: false,
            window_menu: None,
            theme: Theme::default(),
            theme_status: ThemeStatus::default(),
            pinned: PINNED,
            demo_available: true,
            clock: None,
            cyrillic: false,
            order: core::array::from_fn(|index| index),
            drag: None,
            armed: None,
            buttons: 0,
        })
    }

    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Start an ordinary user session instead of the prototype layout: no
    /// window is open, the taskbar shows only open applications and the
    /// launcher no longer offers the protocol test client. Call before any
    /// window opens.
    pub fn start_session(&mut self) {
        for window in &mut self.windows {
            window.visibility = Visibility::Closed;
        }
        self.pinned = 0;
        self.demo_available = false;
    }

    /// Whether this desktop runs an ordinary session.
    pub fn is_session(&self) -> bool {
        self.pinned == 0
    }

    /// Show `time` as hours and minutes of UTC, or hide the clock. Return
    /// the taskbar area to repaint, empty when nothing changed.
    pub fn set_clock(&mut self, time: Option<(u8, u8)>) -> Rect {
        let time = time.filter(|&(hours, minutes)| hours < 24 && minutes < 60);
        if self.clock == time {
            return Rect::default();
        }
        self.clock = time;
        self.clock_bounds()
    }

    pub fn clock(&self) -> Option<(u8, u8)> {
        self.clock
    }

    /// Show the keyboard layout, Russian or Latin, on the taskbar. Return
    /// the area to repaint, empty when nothing changed.
    pub fn set_cyrillic(&mut self, cyrillic: bool) -> Rect {
        if core::mem::replace(&mut self.cyrillic, cyrillic) == cyrillic {
            return Rect::default();
        }
        self.layout_bounds()
    }

    /// The layout indicator's text: `RU` or `EN`.
    pub fn layout_text(&self) -> &'static [u8; 2] {
        if self.cyrillic { b"RU" } else { b"EN" }
    }

    /// The taskbar area that holds the layout indicator, left of the clock.
    pub fn layout_bounds(&self) -> Rect {
        let clock = self.clock_bounds();
        let scale = (self.geometry.title / 12).max(1);
        let width = (2 * 6 + 6) * scale;
        Rect::new(
            clock.x.saturating_sub(width),
            clock.y,
            width.min(clock.x),
            clock.height,
        )
    }

    /// The taskbar area that holds the clock, left of Settings. The space
    /// stays reserved while the clock is hidden, so the taskbar keeps its
    /// layout when the time appears.
    pub fn clock_bounds(&self) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let scale = (self.geometry.title / 12).max(1);
        let width = (CLOCK_TEXT.len() * 6 + 6) * scale;
        let right = self.settings_button().x.saturating_sub(gap);
        Rect::new(
            right.saturating_sub(width),
            bar.y + gap,
            width.min(right),
            bar.height - 2 * gap,
        )
    }

    /// The clock text, such as `09:41 UTC`.
    pub fn clock_text(&self) -> Option<[u8; CLOCK_TEXT.len()]> {
        let (hours, minutes) = self.clock?;
        let mut text = *CLOCK_TEXT;
        text[0] = b'0' + hours / 10;
        text[1] = b'0' + hours % 10;
        text[3] = b'0' + minutes / 10;
        text[4] = b'0' + minutes % 10;
        Some(text)
    }

    pub fn cursor(&self) -> (usize, usize) {
        self.cursor
    }

    pub fn window(&self, index: usize) -> &Window {
        &self.windows[index]
    }

    /// Make Notes available in the launcher and in its startup window.
    pub fn enable_notes(&mut self) {
        self.notes_available = true;
        self.windows[1].application = App::Notes;
    }

    pub fn enable_terminal(&mut self) {
        self.terminal_available = true;
    }

    pub fn enable_files(&mut self) {
        self.files_available = true;
    }

    /// Set the package snapshot before opening any installed windows.
    pub fn set_installed_apps(&mut self, apps: InstalledApps) {
        self.installed = apps;
        self.installed_page = None;
    }

    pub fn package_name(&self, index: u8) -> Option<&PackageName> {
        self.installed.names().get(usize::from(index))
    }

    fn app_label(&self, app: App) -> &[u8] {
        match app {
            App::Demo => b"DEMO",
            App::Notes => b"NOTES",
            App::Terminal => b"TERMINAL",
            App::Files => b"FILES",
            App::Installed(index) => self
                .package_name(index)
                .map_or(b"".as_slice(), |name| name.text().as_bytes()),
        }
    }

    /// Open window indices from back to front, including minimized windows.
    pub fn order(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|&index| !self.closed(index))
    }

    fn default_app(&self, index: usize) -> App {
        if index == 1 && self.notes_available {
            App::Notes
        } else {
            App::Demo
        }
    }

    fn new_window(geometry: Geometry, index: usize, application: App) -> Window {
        let Geometry { width, height, .. } = geometry;
        // The first three keep their places; later windows cascade from the
        // first by a title bar's height each.
        let (x, y) = match index {
            0 => (width / 10, height / 6),
            1 => (width * 2 / 5, height * 3 / 10),
            2 => (width / 4, height * 9 / 20),
            _ => {
                let step = (index - 2) * geometry.title;
                (width / 10 + 2 * step, height / 6 + step)
            }
        };
        Window {
            frame: Rect::new(x, y, width * 3 / 8, height * 3 / 8),
            text: [0; TEXT],
            length: 0,
            visibility: Visibility::Visible,
            application,
            restore: None,
            close: CloseMode::Immediate,
            title: None,
            geometry_chosen: false,
        }
    }

    fn window_label(&self, index: usize) -> &[u8] {
        if self.is_session() {
            return self.app_label(self.windows[index].application);
        }
        let demo = DEMO_LABELS[index];
        if self.closed(index) {
            return if self.default_app(index) == App::Notes {
                b"NOTES"
            } else {
                demo
            };
        }
        match self.windows[index].application {
            App::Demo => demo,
            App::Notes => [b"NOTES 1".as_slice(), b"NOTES", b"NOTES 2"][index],
            app => self.app_label(app),
        }
    }

    fn closed(&self, index: usize) -> bool {
        self.windows[index].visibility == Visibility::Closed
    }

    fn free_window(&self) -> Option<usize> {
        (0..WINDOWS).find(|&index| self.closed(index))
    }

    pub fn focus(&self) -> Option<usize> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&index| self.visible(index))
    }

    /// Apply a window shortcut through the same actions as the title bar and taskbar.
    #[inline(never)]
    pub fn window_shortcut(&mut self, key: NavigationKey) -> Update {
        if self.launcher_open
            || self.settings_open
            || self.window_menu_open()
            || self.buttons & LEFT != 0
        {
            return Update::default();
        }
        let target = match key {
            NavigationKey::NextWindow | NavigationKey::PreviousWindow => self
                .adjacent_window(key == NavigationKey::PreviousWindow)
                .map(Target::Taskbar),
            NavigationKey::CloseWindow => self
                .focus()
                .map(|index| Target::Control(index, Control::Close)),
            _ => None,
        };
        target
            .and_then(|target| self.click(target))
            .unwrap_or_default()
    }

    fn adjacent_window(&self, reverse: bool) -> Option<usize> {
        let focus = self.focus();
        let start = focus.unwrap_or(if reverse { 0 } else { WINDOWS - 1 });
        (1..=WINDOWS)
            .map(|step| {
                if reverse {
                    (start + WINDOWS - step) % WINDOWS
                } else {
                    (start + step) % WINDOWS
                }
            })
            .find(|&index| Some(index) != focus && !self.closed(index))
    }

    fn visible(&self, index: usize) -> bool {
        self.windows[index].visibility == Visibility::Visible
    }

    pub fn taskbar(&self) -> Rect {
        let Geometry {
            width,
            height,
            title,
            ..
        } = self.geometry;
        Rect::new(0, height - title, width, title)
    }

    pub fn launcher_button(&self) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        Rect::new(gap, bar.y + gap, bar.height * 4, bar.height - 2 * gap)
    }

    pub fn launcher_open(&self) -> bool {
        self.launcher_open
    }

    fn applications(&self) -> impl DoubleEndedIterator<Item = App> + '_ {
        [App::Demo, App::Notes, App::Terminal, App::Files]
            .into_iter()
            .filter(|app| {
                self.installed_page.is_none()
                    && match app {
                        App::Demo => self.demo_available,
                        App::Notes => self.notes_available,
                        App::Terminal => self.terminal_available,
                        App::Files => self.files_available,
                        App::Installed(_) => false,
                    }
            })
            .chain(
                self.installed_entries()
                    .map(|index| App::Installed(index as u8)),
            )
    }

    fn installed_page_size(&self) -> usize {
        let bar = self.taskbar();
        // Reserve one row for navigation and one for the capacity message.
        let rows = bar.y.saturating_sub(2 * (bar.height / 6)) / bar.height;
        rows.saturating_sub(2).max(1)
    }

    fn has_more_installed(&self) -> bool {
        self.installed.names().len() > self.installed_page_size()
    }

    fn installed_entries(&self) -> core::ops::Range<usize> {
        let Some(page) = self.installed_page else {
            return 0..0;
        };
        let names = self.installed.names();
        let size = self.installed_page_size();
        let first = (page * size).min(names.len());
        first..(first + size).min(names.len())
    }

    fn launcher_rows(&self) -> usize {
        self.applications().count()
            + usize::from(self.free_window().is_none())
            + usize::from(!self.installed.names().is_empty())
            + usize::from(self.offers_exit())
    }

    /// A session's main launcher page ends with Exit to Console.
    fn offers_exit(&self) -> bool {
        self.is_session() && self.installed_page.is_none()
    }

    fn launcher_row_height(&self) -> usize {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        (bar.y.saturating_sub(2 * gap) / self.launcher_rows()).min(bar.height)
    }

    fn launcher_bounds(&self) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let height = self.launcher_row_height() * self.launcher_rows() + 2 * gap;
        let columns = if self.installed_page.is_some() {
            12
        } else {
            10
        };
        Rect::new(
            gap,
            bar.y - height,
            (bar.width - 2 * gap).min(bar.height * columns),
            height,
        )
    }

    pub fn launcher_item(&self, app: App) -> Rect {
        let Some(item) = self.applications().position(|entry| entry == app) else {
            return Rect::default();
        };
        self.launcher_row(item + usize::from(self.installed_page.is_some()))
    }

    fn launcher_row(&self, index: usize) -> Rect {
        let panel = self.launcher_bounds();
        let height = self.launcher_row_height();
        let gap = self.taskbar().height / 6;
        Rect::new(
            panel.x + gap,
            panel.y + gap + index * height,
            panel.width - 2 * gap,
            height,
        )
    }

    /// The launcher's link rows, computed one at a time so that hit tests
    /// and painting keep small frames on the desktop's one-page stack.
    fn launcher_links(&self) -> impl Iterator<Item = (Target, Rect, &'static [u8])> + '_ {
        (0..3).filter_map(move |slot| self.launcher_link_at(slot))
    }

    #[inline(never)]
    fn launcher_link_at(&self, slot: usize) -> Option<(Target, Rect, &'static [u8])> {
        let installed = !self.installed.names().is_empty();
        if self.installed_page.is_some() {
            let row = self.launcher_row(0);
            let half = row.width / 2;
            return match slot {
                0 => Some((
                    Target::LauncherBack,
                    Rect::new(row.x, row.y, half, row.height),
                    b"BACK".as_slice(),
                )),
                1 if self.has_more_installed() => Some((
                    Target::LauncherMore,
                    Rect::new(row.x + half, row.y, row.width - half, row.height),
                    b"MORE".as_slice(),
                )),
                _ => None,
            };
        }
        let applications = self.applications().count();
        match slot {
            0 if installed => Some((
                Target::BrowseInstalled,
                self.launcher_row(applications),
                b"INSTALLED APPS".as_slice(),
            )),
            2 if self.offers_exit() => Some((
                Target::ExitDesktop,
                self.launcher_row(applications + usize::from(installed)),
                b"EXIT TO CONSOLE".as_slice(),
            )),
            _ => None,
        }
    }

    pub fn launcher_link(&self, target: Target) -> Rect {
        self.launcher_links()
            .find_map(|(link, bounds, _)| (link == target).then_some(bounds))
            .unwrap_or_default()
    }

    fn launcher_targets(&self) -> impl Iterator<Item = Target> + '_ {
        let submenu = self.installed_page.is_some();
        let has_slot = self.free_window().is_some();
        let back = submenu.then_some(Target::LauncherBack);
        let more = (submenu && self.has_more_installed()).then_some(Target::LauncherMore);
        let installed =
            (!submenu && !self.installed.names().is_empty()).then_some(Target::BrowseInstalled);
        let exit = self.offers_exit().then_some(Target::ExitDesktop);
        back.into_iter()
            .chain(more)
            .chain(
                self.applications()
                    .filter(move |_| has_slot)
                    .map(Target::Launch),
            )
            .chain(installed)
            .chain(exit)
    }

    fn select_launcher(&mut self, target: Option<Target>) -> Rect {
        let previous = core::mem::replace(&mut self.launcher_selection, target);
        if previous == target {
            Rect::default()
        } else {
            self.launcher_bounds()
        }
    }

    /// Handle a launcher shortcut or a key owned by the open launcher.
    #[inline(never)]
    pub fn launcher_key(&mut self, key: Key) -> Update {
        if self.buttons & LEFT != 0 {
            return Update::default();
        }
        if key == Key::Navigation(NavigationKey::Menu) {
            let update = self.toggle_launcher();
            if self.launcher_open {
                let first = self.launcher_targets().next();
                self.launcher_selection = first;
            }
            return update;
        }
        if !self.launcher_open {
            return Update::default();
        }
        match key {
            Key::Byte(b'\r') => self.activate_launcher_selection(),
            Key::Navigation(
                key @ (NavigationKey::Up
                | NavigationKey::Down
                | NavigationKey::Home
                | NavigationKey::End),
            ) => self.move_launcher_selection(key),
            _ => Update::default(),
        }
    }

    #[inline(never)]
    fn move_launcher_selection(&mut self, key: NavigationKey) -> Update {
        let count = self.launcher_targets().count();
        if count == 0 {
            return Update::default();
        }
        let current = self
            .launcher_targets()
            .position(|target| Some(target) == self.launcher_selection);
        let index = match key {
            NavigationKey::Up => current.map_or(count - 1, |index| (index + count - 1) % count),
            NavigationKey::Down => current.map_or(0, |index| (index + 1) % count),
            NavigationKey::Home => 0,
            NavigationKey::End => count - 1,
            _ => unreachable!(),
        };
        let selected = self.launcher_targets().nth(index);
        Update {
            damage: self.select_launcher(selected),
            event: None,
        }
    }

    #[inline(never)]
    fn activate_launcher_selection(&mut self) -> Update {
        let Some(target) = self
            .launcher_selection
            .filter(|&selected| self.launcher_targets().any(|target| target == selected))
        else {
            return Update::default();
        };
        let update = self.click(target).unwrap_or_default();
        let next = match target {
            Target::BrowseInstalled | Target::LauncherMore => self
                .launcher_targets()
                .find(|target| matches!(target, Target::Launch(_)))
                .or_else(|| self.launcher_targets().next()),
            Target::LauncherBack => Some(Target::BrowseInstalled),
            _ => None,
        };
        if self.launcher_open {
            self.launcher_selection = next;
        }
        update
    }

    fn show_installed_page(&mut self, page: Option<usize>) -> Update {
        let before = self.launcher_bounds();
        self.installed_page = page;
        self.launcher_selection = None;
        Update {
            damage: before.union(self.launcher_bounds()),
            event: Some(Event::InstalledApps { page }),
        }
    }

    pub fn dismiss_launcher(&mut self) -> Update {
        self.set_launcher(false)
    }

    fn toggle_launcher(&mut self) -> Update {
        let mut update = self.set_launcher(!self.launcher_open);
        if self.settings_open {
            update.damage = update.damage.union(self.dismiss_settings().damage);
        }
        update
    }

    fn set_launcher(&mut self, open: bool) -> Update {
        let before = self.launcher_bounds();
        self.launcher_open = open;
        self.installed_page = None;
        self.launcher_selection = None;
        self.armed = None;
        Update {
            damage: before
                .union(self.launcher_bounds())
                .union(self.launcher_button()),
            event: Some(Event::Launcher { open }),
        }
    }

    pub fn settings_button(&self) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let width = (bar.height * 5).min(bar.width / 4);
        Rect::new(
            bar.width - width - gap,
            bar.y + gap,
            width,
            bar.height - 2 * gap,
        )
    }

    pub fn settings_open(&self) -> bool {
        self.settings_open
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn theme_status(&self) -> ThemeStatus {
        self.theme_status
    }

    /// Changing the theme can affect any visible compositor pixel.
    pub fn set_theme(&mut self, theme: Theme, status: ThemeStatus) -> Rect {
        let changed = self.theme != theme;
        self.theme = theme;
        self.theme_status = status;
        if changed {
            Rect::new(0, 0, self.geometry.width, self.geometry.height)
        } else {
            self.settings_bounds()
        }
    }

    pub fn settings_key(&self, byte: u8) -> Option<Theme> {
        if !self.settings_open {
            return None;
        }
        match byte {
            b'1' => Some(Theme::Default),
            b'2' => Some(Theme::Contrast),
            _ => None,
        }
    }

    fn settings_bounds(&self) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let width = (bar.width - 2 * gap).min(bar.height * 10);
        let height = bar.height * 4 + 2 * gap;
        Rect::new(bar.width - width - gap, bar.y - height, width, height)
    }

    pub fn theme_choice(&self, theme: Theme) -> Rect {
        self.settings_row(1 + theme as usize)
    }

    fn settings_row(&self, row: usize) -> Rect {
        let panel = self.settings_bounds();
        let height = self.taskbar().height;
        let gap = height / 6;
        Rect::new(
            panel.x + gap,
            panel.y + gap + row * height,
            panel.width - 2 * gap,
            height,
        )
    }

    pub fn dismiss_settings(&mut self) -> Update {
        self.set_settings(false)
    }

    fn set_settings(&mut self, open: bool) -> Update {
        self.settings_open = open;
        self.armed = None;
        Update {
            damage: self.settings_bounds().union(self.settings_button()),
            event: Some(Event::Settings { open }),
        }
    }

    fn has_task_button(&self, index: usize) -> bool {
        index < self.pinned || !self.closed(index)
    }

    pub fn task_button(&self, index: usize) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let launcher = self.launcher_button();
        let start = launcher.x + launcher.width + gap;
        let available = self.layout_bounds().x.saturating_sub(start + WINDOWS * gap);
        let width = (available / WINDOWS).min(bar.height * 5);
        // Buttons pack from the left in window order, so a session without
        // pinned windows shows no gaps.
        let position = (0..index)
            .filter(|&other| self.has_task_button(other))
            .count();
        Rect::new(
            start + position * (width + gap),
            bar.y + gap,
            width,
            bar.height - 2 * gap,
        )
    }

    pub fn control(&self, index: usize, control: Control) -> Rect {
        let title = self.title_bar(index);
        let width = ((2 * title.height - 1) / CONTROLS.len()).max(1);
        let side = title.height / 6;
        let from_right = match control {
            Control::Close => 1,
            Control::Maximize => 2,
            Control::Minimize => 3,
        };
        Rect::new(
            title.x + title.width - from_right * width,
            title.y + side,
            width,
            title.height - 2 * side,
        )
    }

    fn task_button_at(&self, x: usize, y: usize) -> Option<usize> {
        (0..WINDOWS)
            .find(|&index| self.has_task_button(index) && self.task_button(index).contains(x, y))
    }

    pub fn window_menu_open(&self) -> bool {
        self.window_menu.is_some()
    }

    fn window_menu_items(&self, window: usize) -> &'static [WindowMenuItem] {
        use WindowMenuItem::*;
        match self.windows[window].visibility {
            Visibility::Visible => &[Minimize, ToggleSize, Close],
            Visibility::Minimized => &[Restore, Close],
            Visibility::Closed => &[],
        }
    }

    fn window_menu_bounds(&self, window: usize) -> Rect {
        let bar = self.taskbar();
        let gap = bar.height / 6;
        let width = (8 * bar.height).min(bar.width - 2 * gap);
        let height = self.window_menu_items(window).len() * bar.height + 2 * gap;
        let x = self
            .task_button(window)
            .x
            .clamp(gap, bar.width - width - gap);
        Rect::new(x, bar.y - height, width, height)
    }

    fn window_menu_row(&self, window: usize, row: usize) -> Rect {
        let panel = self.window_menu_bounds(window);
        let height = self.geometry.title;
        let gap = height / 6;
        Rect::new(
            panel.x + gap,
            panel.y + gap + row * height,
            panel.width - 2 * gap,
            height,
        )
    }

    pub fn window_menu_item(&self, item: WindowMenuItem) -> Rect {
        self.window_menu
            .and_then(|menu| {
                self.window_menu_items(menu.window)
                    .iter()
                    .position(|&current| current == item)
                    .map(|row| self.window_menu_row(menu.window, row))
            })
            .unwrap_or_default()
    }

    pub fn dismiss_window_menu(&mut self) -> Update {
        self.set_window_menu(None)
    }

    #[inline(never)]
    fn set_window_menu(&mut self, next: Option<WindowMenu>) -> Update {
        let previous = core::mem::replace(&mut self.window_menu, next);
        self.armed = None;
        let mut damage = self.taskbar();
        for menu in [previous, next].into_iter().flatten() {
            damage = damage.union(self.window_menu_bounds(menu.window));
        }
        if next.is_some() {
            if self.launcher_open {
                damage = damage.union(self.dismiss_launcher().damage);
            }
            if self.settings_open {
                damage = damage.union(self.dismiss_settings().damage);
            }
        }
        Update {
            damage,
            event: next.or(previous).map(|menu| Event::WindowMenu {
                window: menu.window,
                open: next.is_some(),
            }),
        }
    }

    #[inline(never)]
    fn right_window_menu(&mut self) -> Option<Update> {
        let target = self
            .task_button_at(self.cursor.0, self.cursor.1)
            .filter(|&index| !self.closed(index));
        if target.is_none() && self.window_menu.is_none() {
            return None;
        }
        let next =
            target.filter(|&window| self.window_menu.is_none_or(|menu| menu.window != window));
        Some(self.set_window_menu(next.map(|window| WindowMenu {
            window,
            selected: None,
        })))
    }

    /// Handle Alt+Space and the navigation keys owned by the open window menu.
    #[inline(never)]
    pub fn window_menu_key(&mut self, key: Key) -> Update {
        if self.buttons & LEFT != 0 {
            return Update::default();
        }
        if key == Key::Navigation(NavigationKey::WindowMenu) {
            if self.window_menu_open() {
                return self.dismiss_window_menu();
            }
            if !self.launcher_open
                && !self.settings_open
                && let Some(window) = self.focus()
            {
                return self.set_window_menu(Some(WindowMenu {
                    window,
                    selected: Some(0),
                }));
            }
            return Update::default();
        }
        let Some(menu) = self.window_menu else {
            return Update::default();
        };
        let items = self.window_menu_items(menu.window);
        let count = items.len();
        let selected = match key {
            Key::Navigation(NavigationKey::Up) => menu
                .selected
                .map_or(count - 1, |row| (row + count - 1) % count),
            Key::Navigation(NavigationKey::Down) => {
                menu.selected.map_or(0, |row| (row + 1) % count)
            }
            Key::Navigation(NavigationKey::Home) => 0,
            Key::Navigation(NavigationKey::End) => count - 1,
            Key::Byte(b'\r') => {
                return menu
                    .selected
                    .and_then(|row| items.get(row))
                    .map_or_else(Update::default, |&item| {
                        self.activate_window_menu_item(item)
                    });
            }
            _ => return Update::default(),
        };
        self.window_menu = Some(WindowMenu {
            selected: Some(selected),
            ..menu
        });
        Update {
            damage: self.window_menu_bounds(menu.window),
            event: None,
        }
    }

    #[inline(never)]
    fn activate_window_menu_item(&mut self, item: WindowMenuItem) -> Update {
        use WindowMenuItem::*;
        let Some(menu) = self.window_menu else {
            return Update::default();
        };
        let menu_damage = self.dismiss_window_menu().damage;
        let target = match item {
            Restore => Target::Taskbar(menu.window),
            Minimize => Target::Control(menu.window, Control::Minimize),
            ToggleSize => Target::Control(menu.window, Control::Maximize),
            Close => Target::Control(menu.window, Control::Close),
        };
        let mut update = self.click_window(target).unwrap_or_default();
        update.damage = update.damage.union(menu_damage);
        update
    }

    #[inline(never)]
    fn hit_window_menu(&self, menu: WindowMenu, x: usize, y: usize) -> Target {
        self.window_menu_items(menu.window)
            .iter()
            .enumerate()
            .find(|&(row, _)| self.window_menu_row(menu.window, row).contains(x, y))
            .map_or(Target::DismissWindowMenu, |(_, &item)| {
                Target::WindowMenuItem(item)
            })
    }

    pub fn cursor_box(&self) -> Rect {
        let (width, height) = self.geometry.cursor;
        Rect::new(self.cursor.0, self.cursor.1, width, height)
    }

    /// The title bar of a window.
    pub fn title_bar(&self, index: usize) -> Rect {
        let frame = self.windows[index].frame;
        Rect::new(frame.x, frame.y, frame.width, self.geometry.title)
    }

    /// The lower-right grip, resolved in the same layer as its window.
    pub fn resize_grip(&self, index: usize) -> Rect {
        let frame = self.windows[index].frame;
        let size = self.geometry.title / 2;
        Rect::new(
            frame.x + frame.width - size,
            frame.y + frame.height - size,
            size,
            size,
        )
    }

    /// The front-most window under a point.
    pub fn hit(&self, x: usize, y: usize) -> Target {
        if let Some(menu) = self.window_menu {
            return self.hit_window_menu(menu, x, y);
        }
        if self.launcher_button().contains(x, y) {
            return Target::Launcher;
        }
        if self.settings_button().contains(x, y) {
            return Target::Settings;
        }
        if self.launcher_open {
            if let Some((target, _, _)) = self
                .launcher_links()
                .find(|(_, rect, _)| rect.contains(x, y))
            {
                return target;
            }
            return self
                .applications()
                .find(|&app| self.launcher_item(app).contains(x, y))
                .map_or(Target::DismissLauncher, Target::Launch);
        }
        if self.settings_open {
            if !self.settings_bounds().contains(x, y) {
                return Target::DismissSettings;
            }
            return Theme::ALL
                .into_iter()
                .find(|&theme| self.theme_choice(theme).contains(x, y))
                .map_or(Target::SettingsPanel, Target::ChooseTheme);
        }
        if self.taskbar().contains(x, y) {
            return self
                .task_button_at(x, y)
                .map_or(Target::Desktop, Target::Taskbar);
        }
        for index in self.order().rev() {
            if !self.visible(index) {
                continue;
            }
            if self.title_bar(index).contains(x, y) {
                for control in CONTROLS {
                    if self.control(index, control).contains(x, y) {
                        return Target::Control(index, control);
                    }
                }
                return Target::Title(index);
            }
            if self.windows[index].restore.is_none() && self.resize_grip(index).contains(x, y) {
                return Target::Resize(index);
            }
            if self.windows[index].frame.contains(x, y) {
                return Target::Body(index);
            }
        }
        Target::Desktop
    }

    /// Return the visible surface under the ungrabbed pointer and its pixel.
    pub fn hovered_surface(
        &self,
        scale: usize,
        extent: impl FnOnce(usize) -> Option<Extent>,
    ) -> Option<(usize, (usize, usize))> {
        if self.buttons & LEFT != 0 {
            return None;
        }
        let (x, y) = self.cursor;
        let Target::Body(window) = self.hit(x, y) else {
            return None;
        };
        surface_point(self, window, x, y, scale, extent(window)?).map(|point| (window, point))
    }

    /// Apply one pointer packet: move the cursor, then act on a change of the
    /// left button, then report the result of a move or resize.
    pub fn pointer(&mut self, packet: Packet) -> Update {
        let before = self.cursor_box();
        let old_preview = self.snap_preview();
        let old_target = self.hit(self.cursor.0, self.cursor.1);
        let (width, height) = (self.geometry.width, self.geometry.height);
        self.cursor = (
            offset(self.cursor.0, packet.dx, width - 1),
            offset(self.cursor.1, packet.dy, height - 1),
        );
        let mut damage = before.union(self.cursor_box());
        let (x, y) = self.cursor;
        let pressed = packet.buttons & LEFT != 0 && self.buttons & LEFT == 0;
        let released = packet.buttons & LEFT == 0 && self.buttons & LEFT != 0;
        let right_pressed = packet.buttons & RIGHT != 0
            && self.buttons & RIGHT == 0
            && (packet.buttons | self.buttons) & LEFT == 0;
        self.buttons = packet.buttons;
        if right_pressed && let Some(mut update) = self.right_window_menu() {
            update.damage = update.damage.union(damage);
            return update;
        }
        if let Some(menu) = &mut self.window_menu
            && (pressed || (before.x, before.y) != self.cursor)
            && menu.selected.take().is_some()
        {
            let window = menu.window;
            damage = damage.union(self.window_menu_bounds(window));
        }
        if self.launcher_selection.is_some() && (pressed || (before.x, before.y) != self.cursor) {
            damage = damage.union(self.select_launcher(None));
        }
        let mut event = None;
        if let Some(mut drag) = self.drag {
            if let DragAction::Move { moved, .. } = &mut drag.action {
                *moved |= (before.x, before.y) != self.cursor;
            }
            damage = damage.union(self.drag_window(&mut drag));
            self.drag = Some(drag);
        }
        let target = self.hit(x, y);
        for chrome in [old_target, target] {
            if pressed || released || old_target != target {
                match chrome {
                    Target::Control(index, control) => {
                        damage = damage.union(self.control(index, control))
                    }
                    Target::Taskbar(index) => damage = damage.union(self.task_button(index)),
                    Target::Launcher => damage = damage.union(self.launcher_button()),
                    Target::Launch(app) => damage = damage.union(self.launcher_item(app)),
                    Target::BrowseInstalled
                    | Target::LauncherBack
                    | Target::LauncherMore
                    | Target::ExitDesktop => {
                        damage = damage.union(self.launcher_link(chrome));
                    }
                    Target::Settings => damage = damage.union(self.settings_button()),
                    Target::ChooseTheme(theme) => damage = damage.union(self.theme_choice(theme)),
                    Target::WindowMenuItem(item) => {
                        damage = damage.union(self.window_menu_item(item))
                    }
                    _ => {}
                }
            }
        }
        if pressed {
            if matches!(
                target,
                Target::Control(..)
                    | Target::Taskbar(_)
                    | Target::Launcher
                    | Target::Launch(_)
                    | Target::BrowseInstalled
                    | Target::LauncherBack
                    | Target::LauncherMore
                    | Target::ExitDesktop
                    | Target::DismissLauncher
                    | Target::Settings
                    | Target::ChooseTheme(_)
                    | Target::DismissSettings
                    | Target::WindowMenuItem(_)
                    | Target::DismissWindowMenu
            ) {
                self.armed = Some(target);
            }
            if let Target::Title(index) | Target::Body(index) | Target::Resize(index) = target {
                if self.focus() != Some(index) {
                    damage = damage.union(self.activate(index));
                }
                let window = &self.windows[index];
                let frame = window.frame;
                let action = match target {
                    Target::Title(_) => Some(DragAction::Move {
                        offset: (x - frame.x, y - frame.y),
                        floating: window.restore.map_or(frame, |restore| restore.frame),
                        moved: false,
                    }),
                    Target::Resize(_) => Some(DragAction::Resize {
                        inset: (frame.x + frame.width - x, frame.y + frame.height - y),
                    }),
                    _ => None,
                };
                self.drag = action.map(|action| Drag {
                    window: index,
                    action,
                });
            }
            event = Some(Event::Press { x, y, target });
        } else if released {
            let armed = self.armed.take();
            let action = if armed == Some(target) {
                self.click(target)
            } else {
                None
            };
            let placement = self.snap_target();
            event = Some(match (action, self.drag.take()) {
                (Some(action), _) => {
                    damage = damage.union(action.damage);
                    action.event.expect("click actions emit an event")
                }
                (None, Some(drag)) => {
                    let frame = self.windows[drag.window].frame;
                    match drag.action {
                        DragAction::Move { floating, .. } => {
                            if let Some(placement) = placement {
                                damage = damage.union(self.place_window(
                                    drag.window,
                                    placement,
                                    floating,
                                ));
                                Event::Window {
                                    window: drag.window,
                                    action: placement.action(),
                                }
                            } else {
                                Event::Release {
                                    x,
                                    y,
                                    moved: Some((drag.window, frame.x, frame.y)),
                                }
                            }
                        }
                        DragAction::Resize { .. } => Event::Resized {
                            window: drag.window,
                            width: frame.width,
                            height: frame.height,
                        },
                    }
                }
                (None, None) => Event::Release { x, y, moved: None },
            });
        } else if packet.wheel != 0
            && self.drag.is_none()
            && self.buttons & LEFT == 0
            && matches!(target, Target::Body(_))
        {
            event = Some(Event::Wheel {
                delta: packet.wheel,
            });
        }
        let preview = self.snap_preview();
        if old_preview != preview {
            damage = damage
                .union(old_preview.unwrap_or_default())
                .union(preview.unwrap_or_default());
        }
        Update { damage, event }
    }

    fn snap_target(&self) -> Option<Placement> {
        if !self
            .drag
            .is_some_and(|drag| matches!(drag.action, DragAction::Move { moved: true, .. }))
        {
            return None;
        }
        let (x, y) = self.cursor;
        let edge = (self.geometry.title / 3).max(1);
        if y >= self.taskbar().y {
            None
        } else if x < edge {
            Some(Placement::Left)
        } else if x >= self.geometry.width - edge {
            Some(Placement::Right)
        } else if y < edge {
            Some(Placement::Maximized)
        } else {
            None
        }
    }

    /// The proposed placement shown while the pointer is dragging a title.
    pub fn snap_preview(&self) -> Option<Rect> {
        self.snap_target()
            .map(|placement| self.placement_frame(placement))
    }

    fn placement_frame(&self, placement: Placement) -> Rect {
        let width = self.geometry.width;
        let height = self.taskbar().y;
        let half = width / 2;
        match placement {
            Placement::Left => Rect::new(0, 0, half, height),
            Placement::Right => Rect::new(half, 0, width - half, height),
            Placement::Maximized => Rect::new(0, 0, width, height),
        }
    }

    fn place_window(&mut self, index: usize, placement: Placement, floating: Rect) -> Rect {
        let frame = self.placement_frame(placement);
        let window = &mut self.windows[index];
        let old = window.frame;
        window.frame = frame;
        window.restore = Some(RestoreFrame {
            frame: floating,
            placement,
        });
        window.geometry_chosen = true;
        old.union(frame)
    }

    /// Append a typed byte to the focused window. Backspace removes the last
    /// byte; other control bytes and bytes past the capacity are ignored.
    pub fn key(&mut self, byte: u8) -> Update {
        let Some(focus) = self.focus() else {
            return Update::default();
        };
        let window = &mut self.windows[focus];
        let changed = match byte {
            8 | 0x7f if window.length != 0 => {
                window.length -= 1;
                true
            }
            byte if crate::text::is_printable(byte) && window.length < TEXT => {
                window.text[window.length] = byte;
                window.length += 1;
                true
            }
            _ => false,
        };
        Update {
            damage: if changed {
                window.frame
            } else {
                Rect::default()
            },
            event: None,
        }
    }

    /// Permit the first click on Close to notify this window's client.
    pub fn enable_graceful_close(&mut self, index: usize) {
        let window = &mut self.windows[index];
        if window.close == CloseMode::Immediate {
            window.close = CloseMode::Cooperative;
        }
    }

    pub fn closing(&self, index: usize) -> bool {
        self.windows[index].close == CloseMode::Pending
    }

    /// Apply the client's opening parameters, keeping geometry chosen by the user.
    pub fn configure_window(&mut self, index: usize, options: WindowOptions, scale: usize) -> Rect {
        if self.closed(index) {
            return Rect::default();
        }
        let Geometry { width, title, .. } = self.geometry;
        let bottom = self.taskbar().y;
        let window = &mut self.windows[index];
        let previous = window.frame;
        let title_changed = window.title != options.title;
        window.title = options.title;
        if let Some(extent) = options.preferred_extent
            && scale != 0
            && !window.geometry_chosen
            && self.drag.is_none_or(|drag| drag.window != index)
        {
            let (columns, rows) = extent.size();
            let frame = &mut window.frame;
            let minimum = 2 * title;
            frame.width = (columns + 2).saturating_mul(scale).clamp(minimum, width);
            frame.height = (rows + 1)
                .saturating_mul(scale)
                .saturating_add(title)
                .clamp(minimum, bottom);
            frame.x = frame.x.min(width - frame.width);
            frame.y = frame.y.min(bottom - frame.height);
        }
        if window.visibility != Visibility::Visible {
            Rect::default()
        } else if window.frame != previous {
            previous.union(window.frame)
        } else if title_changed {
            self.title_bar(index)
        } else {
            Rect::default()
        }
    }

    /// Remove a window after its client exits or when forcing it to close.
    pub fn close_window(&mut self, index: usize) -> Rect {
        let mut damage = self.windows[index].frame;
        if self.window_menu.is_some_and(|menu| menu.window == index) {
            damage = damage.union(self.dismiss_window_menu().damage);
        }
        if self.drag.is_some_and(|drag| drag.window == index) {
            damage = damage.union(self.snap_preview().unwrap_or_default());
            self.drag = None;
        }
        let window = &mut self.windows[index];
        window.visibility = Visibility::Closed;
        window.close = CloseMode::Immediate;
        window.restore = None;
        self.with_focus_damage(damage)
    }

    pub fn set_window_status(&mut self, index: usize, text: &[u8]) -> Rect {
        let window = &mut self.windows[index];
        window.length = text.len().min(TEXT);
        window.text[..window.length].copy_from_slice(&text[..window.length]);
        if window.visibility == Visibility::Visible {
            window.frame
        } else {
            Rect::default()
        }
    }

    fn with_focus_damage(&self, frame: Rect) -> Rect {
        let damage = frame.union(self.taskbar());
        self.focus()
            .map_or(damage, |index| damage.union(self.title_bar(index)))
    }

    fn activate(&mut self, index: usize) -> Rect {
        let mut damage = self.windows[index].frame.union(self.taskbar());
        if let Some(previous) = self
            .order()
            .rev()
            .find(|&other| other != index && self.visible(other))
        {
            damage = damage.union(self.title_bar(previous));
        }
        self.raise(index);
        damage
    }

    fn click(&mut self, target: Target) -> Option<Update> {
        match target {
            Target::Launcher => return Some(self.toggle_launcher()),
            Target::DismissLauncher => return Some(self.dismiss_launcher()),
            Target::BrowseInstalled => return Some(self.show_installed_page(Some(0))),
            Target::LauncherBack => return Some(self.show_installed_page(None)),
            Target::LauncherMore => {
                let current = self.installed_page?;
                let pages = self
                    .installed
                    .names()
                    .len()
                    .div_ceil(self.installed_page_size());
                return Some(self.show_installed_page(Some((current + 1) % pages)));
            }
            Target::Settings => {
                let mut update = self.set_settings(!self.settings_open);
                if self.launcher_open {
                    update.damage = update.damage.union(self.dismiss_launcher().damage);
                }
                return Some(update);
            }
            Target::DismissSettings => return Some(self.dismiss_settings()),
            Target::WindowMenuItem(item) => return Some(self.activate_window_menu_item(item)),
            Target::DismissWindowMenu => return Some(self.dismiss_window_menu()),
            Target::ExitDesktop => {
                let mut update = self.dismiss_launcher();
                update.event = Some(Event::ExitDesktop);
                return Some(update);
            }
            Target::ChooseTheme(theme) => {
                return Some(Update {
                    damage: self.theme_choice(theme),
                    event: Some(Event::ChooseTheme(theme)),
                });
            }
            _ => {}
        }
        self.click_window(target)
    }

    fn click_window(&mut self, target: Target) -> Option<Update> {
        let (index, action, damage) = match target {
            Target::Control(index, Control::Minimize) => {
                let window = &mut self.windows[index];
                window.visibility = Visibility::Minimized;
                let frame = window.frame;
                (
                    index,
                    WindowAction::Minimized,
                    self.with_focus_damage(frame),
                )
            }
            Target::Control(index, Control::Maximize) => {
                let window = &mut self.windows[index];
                let old = window.frame;
                let action = if let Some(restore) = window.restore.take() {
                    window.frame = restore.frame;
                    WindowAction::Restored
                } else {
                    self.place_window(index, Placement::Maximized, old);
                    WindowAction::Maximized
                };
                (index, action, old.union(self.activate(index)))
            }
            Target::Control(index, Control::Close)
                if self.windows[index].close == CloseMode::Cooperative =>
            {
                self.windows[index].close = CloseMode::Pending;
                (index, WindowAction::Closing, self.title_bar(index))
            }
            Target::Control(index, Control::Close) => {
                (index, WindowAction::Closed, self.close_window(index))
            }
            Target::Taskbar(index) => {
                let action = match self.windows[index].visibility {
                    Visibility::Visible => WindowAction::Activated,
                    Visibility::Minimized => {
                        self.windows[index].visibility = Visibility::Visible;
                        WindowAction::Restored
                    }
                    Visibility::Closed => {
                        self.windows[index] =
                            Self::new_window(self.geometry, index, self.default_app(index));
                        WindowAction::Opened
                    }
                };
                (index, action, self.activate(index))
            }
            Target::Launch(app) => {
                let index = self.free_window()?;
                let popup = self.dismiss_launcher().damage;
                self.windows[index] = Self::new_window(self.geometry, index, app);
                (
                    index,
                    WindowAction::Opened,
                    popup.union(self.activate(index)),
                )
            }
            _ => return None,
        };
        Some(Update {
            damage,
            event: Some(Event::Window {
                window: index,
                action,
            }),
        })
    }

    fn raise(&mut self, index: usize) {
        let position = self
            .order
            .iter()
            .position(|&window| window == index)
            .expect("every window is ordered");
        self.order[position..].rotate_left(1);
    }

    /// Move or resize from the grabbed edge and repaint both affected frames.
    fn drag_window(&mut self, drag: &mut Drag) -> Rect {
        let width = self.geometry.width;
        let title = self.geometry.title;
        let bottom = self.taskbar().y;
        let window = &mut self.windows[drag.window];
        let frame = &mut window.frame;
        let before = *frame;
        let (x, y) = self.cursor;
        match &mut drag.action {
            DragAction::Move { offset, .. } => {
                if let Some(restore) = window.restore {
                    if (x, y) == (frame.x + offset.0, frame.y + offset.1) {
                        return Rect::default();
                    }
                    window.restore = None;
                    offset.0 = offset.0 * restore.frame.width / frame.width;
                    *frame = restore.frame;
                }
                frame.x = x.saturating_sub(offset.0).min(width - frame.width);
                frame.y = y.saturating_sub(offset.1).min(bottom - title);
            }
            DragAction::Resize { inset } => {
                let minimum = 2 * title;
                frame.width = (x + inset.0)
                    .saturating_sub(frame.x)
                    .clamp(minimum, width - frame.x);
                // A title drag can place the body partly below the work area.
                frame.height = (y + inset.1)
                    .saturating_sub(frame.y)
                    .clamp(minimum, (bottom - frame.y).max(minimum));
            }
        }
        if *frame == before {
            return Rect::default();
        }
        window.geometry_chosen = true;
        before.union(*frame)
    }
}

fn offset(position: usize, delta: i16, limit: usize) -> usize {
    position
        .saturating_add_signed(isize::from(delta))
        .min(limit)
}

/// Colors of the desktop, as 0xRRGGBB.
pub mod colors {
    pub const DESK: u32 = 0x20_30_40;
    pub const BORDER: u32 = 0x05_08_0c;
    pub const BODY: u32 = 0xe6_ec_f2;
    pub const FOCUSED: u32 = 0x64_e8_bc;
    pub const UNFOCUSED: u32 = 0xad_be_d2;
    pub const LABEL: u32 = 0x10_18_24;
    pub const CURSOR: u32 = 0xff_ff_ff;
    pub const CONTRAST_DESK: u32 = 0;
    pub const CONTRAST_FOCUSED: u32 = 0xff_e8_52;
}

fn title_color(theme: Theme, focused: bool) -> u32 {
    match (theme, focused) {
        (Theme::Default, true) => colors::FOCUSED,
        (Theme::Default, false) => colors::UNFOCUSED,
        (Theme::Contrast, true) => colors::CONTRAST_FOCUSED,
        (Theme::Contrast, false) => 0xea_ea_ea,
    }
}

/// Cursor rows, eight cells wide: `#` outline, `o` fill, `.` transparent.
const CURSOR: [&[u8; 8]; 12] = [
    b"#.......",
    b"##......",
    b"#o#.....",
    b"#oo#....",
    b"#ooo#...",
    b"#oooo#..",
    b"#ooooo#.",
    b"#oooooo#",
    b"#ooo####",
    b"#o#oo#..",
    b"##.#oo#.",
    b"#...##..",
];

/// The text scale the console uses for a screen of this size.
pub fn text_scale(width: usize, height: usize) -> usize {
    if width >= 640 && height >= 400 { 2 } else { 1 }
}

/// The desktop's sizes for a screen whose text uses `scale`.
pub fn geometry(width: usize, height: usize, scale: usize) -> Geometry {
    Geometry {
        width,
        height,
        title: 12 * scale,
        cursor: (8 * scale, 12 * scale),
    }
}

/// Repaint `damage`, clipped to the screen: the desktop color, then each
/// visible window that intersects it from back to front, the taskbar, then the cursor.
pub fn render(canvas: &mut (impl Canvas + ?Sized), desktop: &Desktop, damage: Rect, scale: usize) {
    render_with(canvas, desktop, damage, scale, [None; WINDOWS]);
}

/// The application area of a window inside the frame and title.
pub fn body(frame: Rect, title: usize, scale: usize) -> Rect {
    Rect::new(
        frame.x + scale,
        frame.y + title,
        frame.width.saturating_sub(2 * scale),
        frame.height.saturating_sub(title + scale),
    )
}

/// The drawable logical viewport of a window before it is clipped by the
/// work area. Moving the window keeps its viewport.
pub fn body_extent(desktop: &Desktop, window: usize, scale: usize) -> Option<Extent> {
    let bounds = body(
        desktop.window(window).frame,
        desktop.geometry().title,
        scale,
    );
    Extent::new(
        bounds.width.checked_div(scale)?.min(Extent::MAX_DIMENSION),
        bounds.height.checked_div(scale)?.min(Extent::MAX_DIMENSION),
    )
}

/// The surface pixel under screen point `x`, `y` in `window`'s body, where
/// [`render_with`] draws its surface. Return `None` outside the part of the
/// body the surface covers.
pub fn surface_point(
    desktop: &Desktop,
    window: usize,
    x: usize,
    y: usize,
    scale: usize,
    extent: Extent,
) -> Option<(usize, usize)> {
    let (left, top, columns, rows) = surface_area(desktop, window, scale, extent)?;
    let (column, row) = (x.checked_sub(left)? / scale, y.checked_sub(top)? / scale);
    (column < columns && row < rows).then_some((column, row))
}

/// Like [`surface_point`], but clamp a point off the surface to the nearest
/// pixel of the part the body shows. Return `None` only when the body shows
/// no pixel.
pub fn surface_clamp(
    desktop: &Desktop,
    window: usize,
    x: usize,
    y: usize,
    scale: usize,
    extent: Extent,
) -> Option<(usize, usize)> {
    let (left, top, columns, rows) = surface_area(desktop, window, scale, extent)?;
    Some((
        (x.saturating_sub(left) / scale).min(columns - 1),
        (y.saturating_sub(top) / scale).min(rows - 1),
    ))
}

/// The screen corner of `window`'s surface and the columns and rows of it
/// that the body shows, at least one each.
fn surface_area(
    desktop: &Desktop,
    window: usize,
    scale: usize,
    extent: Extent,
) -> Option<(usize, usize, usize, usize)> {
    if !desktop.visible(window) {
        return None;
    }
    let bounds = body(
        desktop.window(window).frame,
        desktop.geometry().title,
        scale,
    );
    let visible = desktop
        .taskbar()
        .y
        .saturating_sub(bounds.y)
        .min(bounds.height);
    let (width, height) = extent.size();
    let columns = bounds.width.checked_div(scale)?.min(width);
    let rows = (visible / scale).min(height);
    (columns != 0 && rows != 0).then_some((bounds.x, bounds.y, columns, rows))
}

/// A press on a client surface, which holds the pointer for that surface
/// until the button is released. The holder receives each new surface pixel
/// under the cursor, clamped to the surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceGrab {
    window: usize,
    extent: Extent,
    last: (usize, usize),
}

impl SurfaceGrab {
    /// Start a grab with a press at screen point `x`, `y`. Return the grab
    /// and the pressed pixel, or `None` when the point is off the surface.
    pub fn press(
        desktop: &Desktop,
        window: usize,
        x: usize,
        y: usize,
        scale: usize,
        extent: Extent,
    ) -> Option<(Self, (usize, usize))> {
        let last = surface_point(desktop, window, x, y, scale, extent)?;
        Some((
            Self {
                window,
                extent,
                last,
            },
            last,
        ))
    }

    pub fn window(&self) -> usize {
        self.window
    }

    /// The pixel under the cursor at screen point `x`, `y`, when it differs
    /// from the last one the holder received.
    pub fn motion(
        &mut self,
        desktop: &Desktop,
        x: usize,
        y: usize,
        scale: usize,
    ) -> Option<(usize, usize)> {
        let point = surface_clamp(desktop, self.window, x, y, scale, self.extent)?;
        (point != self.last).then(|| {
            self.last = point;
            point
        })
    }

    /// End the grab at screen point `x`, `y` and return the release pixel.
    pub fn release(self, desktop: &Desktop, x: usize, y: usize, scale: usize) -> (usize, usize) {
        surface_clamp(desktop, self.window, x, y, scale, self.extent).unwrap_or(self.last)
    }
}

/// A compositor-owned presentation ready to paint.
#[derive(Clone, Copy)]
pub enum Content<'a> {
    Raster(&'a dyn Image),
    Commands(Frame, &'a [AtomicU32; PAYLOAD_WORDS]),
}

/// Like [`render`], but show a client surface in the body of each window
/// that has one, scaled like the text, instead of the window's own text.
pub fn render_with(
    canvas: &mut (impl Canvas + ?Sized),
    desktop: &Desktop,
    damage: Rect,
    scale: usize,
    surfaces: [Option<Content<'_>>; WINDOWS],
) {
    let Geometry { width, height, .. } = desktop.geometry();
    let area = damage.intersect(Rect::new(0, 0, width, height));
    if area.is_empty() {
        return;
    }
    let mut canvas = Clip::new(canvas, area);
    let backdrop = match desktop.theme() {
        Theme::Default => colors::DESK,
        Theme::Contrast => colors::CONTRAST_DESK,
    };
    canvas.fill_rect(area.x, area.y, area.width, area.height, backdrop);
    for index in desktop.order() {
        if desktop.visible(index) && !desktop.window(index).frame.intersect(area).is_empty() {
            render_window(&mut canvas, desktop, index, scale, surfaces[index], area);
        }
    }
    if let Some(preview) = desktop.snap_preview() {
        render_snap_preview(&mut canvas, preview, scale);
    }
    if !desktop.taskbar().intersect(area).is_empty() {
        render_taskbar(&mut canvas, desktop, scale);
    }
    if desktop.launcher_open() && !desktop.launcher_bounds().intersect(area).is_empty() {
        render_launcher(&mut canvas, desktop, scale);
    }
    if desktop.settings_open() && !desktop.settings_bounds().intersect(area).is_empty() {
        render_settings(&mut canvas, desktop, scale);
    }
    if let Some(menu) = desktop.window_menu
        && !desktop
            .window_menu_bounds(menu.window)
            .intersect(area)
            .is_empty()
    {
        render_window_menu(&mut canvas, desktop, menu, scale);
    }
    let (x, y) = desktop.cursor();
    for (row, cells) in CURSOR.iter().enumerate() {
        for (column, cell) in cells.iter().enumerate() {
            let color = match cell {
                b'#' => colors::BORDER,
                b'o' => colors::CURSOR,
                _ => continue,
            };
            canvas.fill_rect(x + column * scale, y + row * scale, scale, scale, color);
        }
    }
}

fn render_snap_preview(canvas: &mut impl Canvas, frame: Rect, scale: usize) {
    let Rect {
        x,
        y,
        width,
        height,
    } = frame;
    let ink = colors::CURSOR;
    canvas.fill_rect(x, y, width, scale, ink);
    canvas.fill_rect(x, y + height - scale, width, scale, ink);
    canvas.fill_rect(x, y, scale, height, ink);
    canvas.fill_rect(x + width - scale, y, scale, height, ink);
}

// Keep the large window and panel paint frames separate on the desktop's
// one-page user stack. The compositor paints them sequentially.
#[inline(never)]
fn render_window(
    canvas: &mut impl Canvas,
    desktop: &Desktop,
    index: usize,
    scale: usize,
    surface: Option<Content<'_>>,
    damage: Rect,
) {
    let window = desktop.window(index);
    let Rect {
        x,
        y,
        width,
        height,
    } = window.frame;
    let title = desktop.geometry().title;
    let border = scale;
    canvas.fill_rect(x, y, width, height, colors::BORDER);
    let color = title_color(desktop.theme(), desktop.focus() == Some(index));
    canvas.fill_rect(
        x + border,
        y + border,
        width - 2 * border,
        title - border,
        color,
    );
    canvas.fill_rect(
        x + border,
        y + title,
        width - 2 * border,
        height - title - border,
        colors::BODY,
    );
    let inset = 4 * scale;
    let columns = (width - 2 * inset) / (6 * scale);
    let title_columns = desktop
        .control(index, Control::Minimize)
        .x
        .saturating_sub(x + inset)
        / (6 * scale);
    let label = if desktop.closing(index) {
        b"Closing - click X to force"
    } else if let Some(title) = &window.title {
        title.as_bytes()
    } else {
        desktop.window_label(index)
    };
    draw_text(
        canvas,
        x + inset,
        y + (title - 7 * scale).div_ceil(2),
        scale,
        colors::LABEL,
        &label[..label.len().min(title_columns)],
    );
    for control in CONTROLS {
        render_control(canvas, desktop, index, control, scale);
    }
    let body = body(window.frame, title, scale);
    let mut clip = Clip::new(canvas, body.intersect(damage));
    match surface {
        Some(Content::Raster(image)) => render_image(&mut clip, image, body.x, body.y, scale),
        Some(Content::Commands(frame, words)) => {
            frame.paint_commands(words, &mut clip, body.x, body.y, scale);
        }
        None => {
            let text = window.text();
            draw_text(
                &mut clip,
                x + inset,
                y + title + inset,
                scale,
                colors::LABEL,
                &text[..text.len().min(columns)],
            );
        }
    }
    if window.restore.is_some() {
        return;
    }
    let grip = desktop.resize_grip(index);
    canvas.fill_rect(grip.x, grip.y, grip.width, grip.height, colors::UNFOCUSED);
    for (column, row) in [(2, 4), (3, 3), (4, 2), (4, 4)] {
        canvas.fill_rect(
            grip.x + column * scale,
            grip.y + row * scale,
            scale,
            scale,
            colors::LABEL,
        );
    }
}

fn render_control(
    canvas: &mut impl Canvas,
    desktop: &Desktop,
    index: usize,
    control: Control,
    scale: usize,
) {
    let button = desktop.control(index, control);
    let hovered =
        desktop.hit(desktop.cursor.0, desktop.cursor.1) == Target::Control(index, control);
    let pressed = desktop.armed == Some(Target::Control(index, control));
    let background = match (hovered, pressed, control) {
        (true, true, Control::Close) => 0xa3_32_43,
        (true, false, Control::Close) => 0xc5_3c_4f,
        (true, true, _) => 0x68_82_94,
        (true, false, _) => 0xe6_ec_f2,
        _ => 0xc6_d7_e2,
    };
    canvas.fill_rect(
        button.x,
        button.y,
        button.width - 1,
        button.height,
        background,
    );
    let glyph = match control {
        Control::Minimize => [0, 0, 0, 0, 0b11111],
        Control::Maximize if desktop.windows[index].restore.is_some() => {
            [0b01111, 0b01001, 0b11111, 0b10100, 0b11100]
        }
        Control::Maximize => [0b11111, 0b10001, 0b10001, 0b10001, 0b11111],
        Control::Close => [0b10001, 0b01010, 0b00100, 0b01010, 0b10001],
    };
    let ink = if hovered && control == Control::Close {
        colors::CURSOR
    } else {
        colors::LABEL
    };
    let left = button.x + button.width.saturating_sub(5 * scale) / 2;
    let top = button.y + button.height.saturating_sub(5 * scale) / 2;
    let mut clip = Clip::new(canvas, button);
    for (row, bits) in glyph.into_iter().enumerate() {
        for column in 0..5 {
            if bits & (1 << (4 - column)) != 0 {
                clip.fill_rect(left + column * scale, top + row * scale, scale, scale, ink);
            }
        }
    }
}

#[inline(never)]
fn render_taskbar(canvas: &mut impl Canvas, desktop: &Desktop, scale: usize) {
    let bar = desktop.taskbar();
    canvas.fill_rect(bar.x, bar.y, bar.width, bar.height, colors::LABEL);
    canvas.fill_rect(bar.x, bar.y, bar.width, scale, colors::BORDER);
    let hover = desktop.hit(desktop.cursor.0, desktop.cursor.1);
    let launcher = desktop.launcher_button();
    let fill = match (desktop.launcher_open(), hover == Target::Launcher) {
        (_, true) => 0x50_69_7f,
        (true, false) => 0x2b_53_59,
        _ => 0x32_44_58,
    };
    canvas.fill_rect(
        launcher.x,
        launcher.y,
        launcher.width,
        launcher.height,
        fill,
    );
    draw_button_label(canvas, launcher, scale, colors::CURSOR, b"APPS");
    let settings = desktop.settings_button();
    let fill = match (desktop.settings_open(), hover == Target::Settings) {
        (_, true) => 0x50_69_7f,
        (true, false) => 0x2b_53_59,
        _ => 0x32_44_58,
    };
    canvas.fill_rect(
        settings.x,
        settings.y,
        settings.width,
        settings.height,
        fill,
    );
    draw_button_label(canvas, settings, scale, colors::CURSOR, b"SETTINGS");
    for index in (0..WINDOWS).filter(|&index| desktop.has_task_button(index)) {
        let button = desktop.task_button(index);
        let target = Target::Taskbar(index);
        let focused = desktop.focus() == Some(index);
        let fill = match (
            hover == target,
            desktop.armed == Some(target),
            desktop.windows[index].visibility,
        ) {
            (true, true, _) => 0x22_5b_58,
            (true, false, _) => 0x50_69_7f,
            (_, _, _) if focused => 0x2b_53_59,
            (_, _, Visibility::Visible | Visibility::Minimized) => 0x32_44_58,
            _ => 0x24_31_43,
        };
        canvas.fill_rect(button.x, button.y, button.width, button.height, fill);
        if focused {
            canvas.fill_rect(
                button.x,
                button.y + button.height - scale,
                button.width,
                scale,
                title_color(desktop.theme(), true),
            );
        }
        let ink = if desktop.windows[index].visibility == Visibility::Closed {
            colors::UNFOCUSED
        } else {
            colors::CURSOR
        };
        draw_button_label(canvas, button, scale, ink, desktop.window_label(index));
    }
    let layout = desktop.layout_bounds();
    draw_text(
        canvas,
        layout.x + 3 * scale,
        layout.y + layout.height.saturating_sub(7 * scale) / 2,
        scale,
        colors::CURSOR,
        desktop.layout_text(),
    );
    if let Some(text) = desktop.clock_text() {
        let clock = desktop.clock_bounds();
        draw_text(
            canvas,
            clock.x + 3 * scale,
            clock.y + clock.height.saturating_sub(7 * scale) / 2,
            scale,
            colors::CURSOR,
            &text,
        );
    }
}

fn draw_button_label(
    canvas: &mut impl Canvas,
    button: Rect,
    scale: usize,
    color: u32,
    label: &[u8],
) {
    let inset = 3 * scale;
    let columns = button.width.saturating_sub(2 * inset) / (6 * scale);
    draw_text(
        canvas,
        button.x + inset,
        button.y + button.height.saturating_sub(7 * scale) / 2,
        scale,
        color,
        &label[..label.len().min(columns)],
    );
}

#[inline(never)]
fn render_window_menu(canvas: &mut impl Canvas, desktop: &Desktop, menu: WindowMenu, scale: usize) {
    use WindowMenuItem::*;
    let panel = desktop.window_menu_bounds(menu.window);
    canvas.fill_rect(panel.x, panel.y, panel.width, panel.height, colors::BORDER);
    let hover = desktop.hit_window_menu(menu, desktop.cursor.0, desktop.cursor.1);
    for (index, &item) in desktop.window_menu_items(menu.window).iter().enumerate() {
        let bounds = desktop.window_menu_row(menu.window, index);
        let selected = menu.selected == Some(index);
        let target = Target::WindowMenuItem(item);
        let fill = if selected {
            0x2b_53_59
        } else if menu.selected.is_none() && hover == target {
            if desktop.armed == Some(target) {
                0x22_5b_58
            } else {
                0x50_69_7f
            }
        } else {
            0x32_44_58
        };
        let label: &[u8] = match item {
            Restore => b"RESTORE",
            Minimize => b"MINIMIZE",
            ToggleSize if desktop.windows[menu.window].restore.is_some() => b"RESTORE SIZE",
            ToggleSize => b"MAXIMIZE",
            Close if desktop.closing(menu.window) => b"FORCE CLOSE",
            Close => b"CLOSE",
        };
        canvas.fill_rect(bounds.x, bounds.y, bounds.width, bounds.height, fill);
        if selected {
            canvas.fill_rect(bounds.x, bounds.y, scale, bounds.height, colors::FOCUSED);
        }
        draw_button_label(canvas, bounds, scale, colors::CURSOR, label);
    }
}

#[inline(never)]
fn render_launcher(canvas: &mut impl Canvas, desktop: &Desktop, scale: usize) {
    let panel = desktop.launcher_bounds();
    canvas.fill_rect(panel.x, panel.y, panel.width, panel.height, colors::BORDER);
    let full = desktop.free_window().is_none();
    let hover = desktop.hit(desktop.cursor.0, desktop.cursor.1);
    for app in desktop.applications() {
        let bounds = desktop.launcher_item(app);
        render_launcher_item(
            canvas,
            desktop,
            scale,
            hover,
            (Target::Launch(app), bounds, desktop.app_label(app)),
            !full,
        );
    }
    for link in desktop.launcher_links() {
        render_launcher_item(canvas, desktop, scale, hover, link, true);
    }
    if full {
        let row = desktop.launcher_row(desktop.launcher_rows() - 1);
        draw_button_label(canvas, row, scale, colors::UNFOCUSED, b"ALL WINDOWS IN USE");
    }
}

fn render_launcher_item(
    canvas: &mut impl Canvas,
    desktop: &Desktop,
    scale: usize,
    hover: Target,
    (target, bounds, label): (Target, Rect, &[u8]),
    enabled: bool,
) {
    let selected = desktop.launcher_selection == Some(target);
    let hover = desktop.launcher_selection.is_none() && hover == target;
    let fill = match (enabled, hover, desktop.armed == Some(target)) {
        (false, _, _) => 0x24_31_43,
        (true, _, _) if selected => 0x2b_53_59,
        (true, true, true) => 0x22_5b_58,
        (true, true, false) => 0x50_69_7f,
        _ => 0x32_44_58,
    };
    let ink = if enabled {
        colors::CURSOR
    } else {
        colors::UNFOCUSED
    };
    canvas.fill_rect(bounds.x, bounds.y, bounds.width, bounds.height, fill);
    if enabled && selected {
        canvas.fill_rect(bounds.x, bounds.y, scale, bounds.height, colors::FOCUSED);
    }
    draw_button_label(canvas, bounds, scale, ink, label);
}

#[inline(never)]
fn render_settings(canvas: &mut impl Canvas, desktop: &Desktop, scale: usize) {
    let panel = desktop.settings_bounds();
    canvas.fill_rect(panel.x, panel.y, panel.width, panel.height, colors::BORDER);
    draw_button_label(
        canvas,
        desktop.settings_row(0),
        scale,
        colors::CURSOR,
        b"APPEARANCE",
    );
    let hover = desktop.hit(desktop.cursor.0, desktop.cursor.1);
    for theme in Theme::ALL {
        let row = desktop.theme_choice(theme);
        let target = Target::ChooseTheme(theme);
        let (fill, ink) = match (desktop.theme() == theme, hover == target) {
            (true, _) => (title_color(theme, true), colors::LABEL),
            (false, true) => (0x50_69_7f, colors::CURSOR),
            _ => (0x32_44_58, colors::CURSOR),
        };
        let label: &[u8] = match theme {
            Theme::Default => b"1 DEFAULT",
            Theme::Contrast => b"2 CONTRAST",
        };
        canvas.fill_rect(row.x, row.y, row.width, row.height, fill);
        draw_button_label(canvas, row, scale, ink, label);
    }
    let status: &[u8] = match desktop.theme_status() {
        ThemeStatus::Default => b"DEFAULT IN USE",
        ThemeStatus::Saved => b"SAVED TO DISK",
        ThemeStatus::SessionOnly => b"SESSION ONLY",
    };
    draw_button_label(
        canvas,
        desktop.settings_row(3),
        scale,
        colors::CURSOR,
        status,
    );
}

/// Draw a surface with its corner at `left`, `top`, merging runs of equal
/// pixels in each row into one rectangle.
fn render_image(
    canvas: &mut impl Canvas,
    image: &dyn Image,
    left: usize,
    top: usize,
    scale: usize,
) {
    for y in 0..surface::HEIGHT {
        let mut start = 0;
        while start < surface::WIDTH {
            let color = image.pixel(start, y);
            let mut end = start + 1;
            while end < surface::WIDTH && image.pixel(end, y) == color {
                end += 1;
            }
            canvas.fill_rect(
                left + start * scale,
                top + y * scale,
                (end - start) * scale,
                scale,
                color,
            );
            start = end;
        }
    }
}
