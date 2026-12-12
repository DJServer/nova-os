//! The user-space desktop. One image plays three roles:
//!
//! - **Server with clients.** Started by the boot console's `run desktop`, it
//!   may share buffers. It starts two clients and can launch another
//!   from the Apps menu. It gives each client its own surface and sends keys,
//!   focus changes and presses to their window, and ungrabbed pointer
//!   motion to the visible surface under it. A
//!   press on a surface holds the pointer for its client, which then receives
//!   moves and the release. See ADR 0086, ADR 0087 and ADR 0092.
//! - **Standalone server.** Started by the shell's `run-desktop`, it cannot
//!   share buffers and keeps the typed text in its own windows. See ADR 0085.
//! - **Test client.** Started by the server with `client N`, it draws into
//!   its surface through the window library and presents a frame after each
//!   change. It marks its last press and draws a bar along its bottom edge
//!   while its window has focus, and draws the stroke of each drag. Window 1
//!   always runs one; window 2 runs the notes application from the RAM
//!   filesystem when it is there (ADR 0091).
//!
//! The server reports presses, releases, typed text and composited frames on
//! the console after painting them, and returns the screen on Escape. It
//! composes each repaint off-screen in bands and copies them to the
//! framebuffer, so every damaged pixel is written once. See ADR 0088.

#![no_std]
#![no_main]

extern crate alloc;

mod files_window;
mod terminal;

use alloc::vec::Vec;
use core::{cell::UnsafeCell, fmt::Write, sync::atomic::AtomicU32};
use nova_abi::{
    clipboard::{self, Served},
    desktop::{
        self, App, Content, Desktop, Event, Rect, SurfaceGrab, Target, ThemeStatus, Update,
        Visibility, WINDOWS, WindowAction,
    },
    desktop_apps::PackageName,
    display::{ESCAPE, InputEvent},
    keyboard::{Key, NavigationKey},
    paint::{self, Canvas, draw_text},
    surface::Event as ClientEvent,
    surface::{self, Extent, Frame, Layout, Surface, SurfaceCanvas, WindowOptions},
    trail::Trail,
    user::{
        DESKTOP_EXIT_RETRY, DESKTOP_FILES_MODE, DESKTOP_TERMINAL_MODE, TASK_BUSY, TASK_DENIED,
        TASK_EXITED, TASK_NOT_FOUND,
    },
};
use nova_user::{
    console::Console,
    display,
    heap::HeapAllocator,
    process::{self, Args},
    window::{self, Application},
};

/// The server takes its off-screen band from the task heap, so clients from
/// the same image do not carry it.
#[global_allocator]
static HEAP: HeapAllocator = HeapAllocator;

nova_user::entry!(main);
// The server and its windows nest painting, VFS and layout frames deeper
// than one page. Keep in step with `files_window::DESKTOP_STACK_BYTES`.
nova_user::stack_size!(64 * 1024);

/// Pixels in the server's off-screen band: 7 rows of a 2048-pixel screen,
/// 56 KiB of the 64 KiB task heap.
const BAND_PIXELS: usize = 2048 * 7;

/// The desktop clipboard (docs/adr/gui-clipboard.md).
struct ClipboardCell(UnsafeCell<clipboard::Store>);

// SAFETY: Only the server task's single thread touches the clipboard, through
// the one reference `serve_clipboard` takes and drops before returning.
// Window tasks share this image but never call `serve_clipboard`.
unsafe impl Sync for ClipboardCell {}

static CLIPBOARD: ClipboardCell = ClipboardCell(UnsafeCell::new(clipboard::Store::new()));

/// Answer the windows' clipboard requests. Only the focused window may copy
/// or paste; the log records sizes, never the text.
fn serve_clipboard(clients: &mut Clients, focus: Option<usize>) {
    // SAFETY: See `ClipboardCell`: this is the only reference, and it does
    // not outlive this call.
    let store = unsafe { &mut *CLIPBOARD.0.get() };
    for (window, client) in clients.iter_mut().enumerate() {
        let Some(client) = client else {
            store.forget(window);
            continue;
        };
        let mut seen = client.clip_seen;
        let served = store.serve(&client.surface(), window, focus == Some(window), &mut seen);
        client.clip_seen = seen;
        match served {
            Some(Served::Copied(bytes)) => {
                let _ = writeln!(
                    Console,
                    "Desktop: window {} copied {bytes} bytes",
                    window + 1
                );
            }
            Some(Served::Pasted(bytes)) => {
                let _ = writeln!(
                    Console,
                    "Desktop: window {} pasted {bytes} bytes",
                    window + 1
                );
            }
            Some(Served::Chunk) | None => {}
        }
    }
}

/// The server's copies of the last frame each client presented.
static FRAMES: [[AtomicU32; surface::PAYLOAD_WORDS]; WINDOWS] =
    [const { [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS] }; WINDOWS];

fn main(args: Args<'_>) -> u64 {
    // Keep the mode-specific frames separate on the one-page user stack.
    match args.arguments() {
        ["client", number] => client(number),
        [DESKTOP_TERMINAL_MODE] => terminal::run(),
        [DESKTOP_FILES_MODE] => files_window::run(),
        _ => server(),
    }
}

/// The server's side of one client.
struct Client {
    id: u64,
    address: u64,
    /// Completion already collected if the task ended before its grant.
    completed: Option<u64>,
    /// The last presentation number consumed, even when it was malformed.
    sequence: u32,
    frame: Option<Frame>,
    /// Latest window geometry, and the configuration in the client's ring.
    requested: Layout,
    sent: Layout,
    /// Whether the last event was dropped, so a full ring is reported once.
    dropping: bool,
    /// The latest move not yet queued: a newer move replaces it.
    pending: Option<(u16, u16)>,
    /// The latest hover state, held outside the ring until it is idle.
    hover: Option<ClientEvent>,
    /// Moves queued during the current grab.
    moves: u32,
    /// The last clipboard request word taken from the mailbox.
    clip_seen: u32,
}

type Clients = [Option<Client>; WINDOWS];

impl Client {
    fn surface(&self) -> Surface<'_> {
        // SAFETY: The server owns this mapping. Closing consumes the client
        // and destroys the buffer only after its other mapping is retired.
        unsafe { window::surface_at(self.address) }
    }

    fn close(self) -> Result<(), u64> {
        if self.completed.is_none() {
            display::close_client(self.id)?;
        }
        display::destroy_buffer(self.address)?;
        Ok(())
    }

    fn resize(&mut self, extent: Extent) {
        if matches!(self.requested, Layout::Commands(_)) {
            self.requested = Layout::Commands(extent);
        }
    }

    /// Keep at most one resize in flight. Retrying a full ring retains the
    /// latest request without racing older pointer events.
    fn flush_resize(&mut self) {
        if let Layout::Commands(extent) = self.requested
            && self.requested != self.sent
            && self
                .frame
                .is_some_and(|frame| frame.extent() == self.sent.extent())
            && self.surface().send_event(ClientEvent::Resize(extent))
        {
            self.sent = self.requested;
        }
    }

    fn pointer_extent(&self) -> Option<Extent> {
        let current = self.requested.extent();
        match self.requested {
            Layout::Raster => Some(current),
            Layout::Commands(_) if self.requested == self.sent => self
                .frame
                .filter(|frame| frame.extent() == current)
                .map(Frame::extent),
            Layout::Commands(_) => None,
        }
    }

    /// Queue an event after any pending move and report the first event
    /// dropped by a full ring. A move that does not fit is dropped silently:
    /// the event behind it carries a newer position.
    fn send(&mut self, window: usize, event: ClientEvent) {
        if !self.flush() {
            self.pending = None;
        }
        if self.surface().send_event(event) {
            self.dropping = false;
        } else if !self.dropping {
            self.dropping = true;
            let _ = writeln!(Console, "Desktop: window {} dropped an event", window + 1);
        }
    }

    /// Replace the pending move and try to queue it.
    fn move_to(&mut self, (x, y): (usize, usize)) {
        self.pending = Some((x as u16, y as u16));
        self.flush();
    }

    /// Send at most one hover update into an otherwise empty input ring.
    fn flush_hover(&mut self) {
        if let Some(event) = self.hover
            && self.surface().send_event_if_idle(event)
        {
            self.hover = None;
        }
    }

    /// Queue the pending move if the ring has room. Return false when it
    /// stays pending.
    fn flush(&mut self) -> bool {
        let Some((x, y)) = self.pending else {
            return true;
        };
        let queued = self.surface().send_event(ClientEvent::Move { x, y });
        if queued {
            self.pending = None;
            self.moves += 1;
        }
        queued
    }
}

struct Session {
    model: Desktop,
    screen: display::Display,
    band: Vec<u32>,
    scale: usize,
    clients: Option<Clients>,
    notes: Option<u64>,
}

#[inline(never)]
fn server() -> u64 {
    let Some(screen) = attach_screen() else {
        return 1;
    };
    // Keep the session off the one-page user stack. Fallible allocation
    // gives the same failure path as allocating the paint band.
    let mut session = Vec::new();
    match initialize(&mut session, screen) {
        Ok(session) => {
            // The package listing needs a caller-stack packet. Read it after
            // initialization returns its frame on the one-page user stack.
            if session.clients.is_some() {
                load_installed_apps(&mut session.model);
            }
            run_server(session)
        }
        Err(status) => status,
    }
}

/// Keep display-denial reporting separate from allocating the desktop model.
#[inline(never)]
fn attach_screen() -> Option<display::Display> {
    match display::attach() {
        Ok(screen) => Some(screen),
        Err(status) => {
            let reason = match status {
                TASK_DENIED => "access denied",
                TASK_BUSY => "in use",
                _ => "unavailable",
            };
            let _ = writeln!(Console, "Display {reason}.");
            None
        }
    }
}

/// Return the initialization stack to the task before entering the paint loop.
#[inline(never)]
fn initialize(session: &mut Vec<Session>, screen: display::Display) -> Result<&mut Session, u64> {
    let (width, height) = screen.dimensions();
    let scale = desktop::text_scale(width, height);
    let Some(mut model) = Desktop::new(desktop::geometry(width, height, scale)) else {
        let _ = writeln!(Console, "Display too small.");
        return Err(1);
    };
    if let Ok(theme) = display::load_theme() {
        model.set_theme(theme, ThemeStatus::Saved);
    }
    let mut band = Vec::new();
    if session.try_reserve_exact(1).is_err() || band.try_reserve_exact(BAND_PIXELS).is_err() {
        let _ = writeln!(Console, "Desktop memory unavailable.");
        return Err(DESKTOP_EXIT_RETRY);
    }
    band.resize(BAND_PIXELS, 0);
    let notes = display::find_executable("notes.elf");
    let clients = match start_clients(&mut model, notes, scale) {
        Ok(clients) => clients,
        Err(reason) => {
            let _ = writeln!(Console, "Desktop clients unavailable: {reason}.");
            return Err(DESKTOP_EXIT_RETRY);
        }
    };
    session.push(Session {
        model,
        screen,
        band,
        scale,
        clients,
        notes,
    });
    Ok(&mut session[0])
}

#[inline(never)]
fn load_installed_apps(model: &mut Desktop) {
    if let Ok(apps) = display::installed_apps() {
        #[cfg(feature = "desktop-fault-probe")]
        if !apps.names().is_empty() && display::package_scope_is_read_only() {
            let _ = writeln!(
                Console,
                "Desktop package scope: raw launch and mutations denied."
            );
        }
        model.set_installed_apps(apps);
    }
}

#[inline(never)]
fn run_server(session: &mut Session) -> u64 {
    let Session {
        model,
        screen,
        band,
        scale,
        clients,
        notes,
    } = session;
    let (scale, notes) = (*scale, *notes);
    let (width, height) = screen.dimensions();
    let mut painter = Painter {
        screen,
        band,
        scale,
        repaints: 0,
        damaged: 0,
    };
    painter.draw(model, clients, Rect::new(0, 0, width, height));
    report_theme(model);
    let (x, y) = model.cursor();
    let (first, second) = (model.window(0).frame, model.window(1).frame);
    let _ = writeln!(
        Console,
        "Desktop: {width}x{height} cursor {x},{y} window 1 {},{} window 2 {},{} size {}x{} title {}. Escape closes.",
        first.x,
        first.y,
        second.x,
        second.y,
        first.width,
        first.height,
        model.geometry().title,
    );
    let mut packets = 0_u32;
    let mut damage = Rect::default();
    // The focus before the latest pointer packet.
    let mut previous = model.focus();
    // The client surface that a press holds the pointer for.
    let mut grab = None;
    let mut hover = None;
    let mut clock = Clock {
        checked: None,
        reported: false,
    };
    #[cfg(feature = "desktop-fault-probe")]
    let mut hold_first_ack = false;
    #[cfg(not(feature = "desktop-fault-probe"))]
    let hold_first_ack = false;
    if let Some(clients) = clients.as_mut() {
        update_hover(clients, &mut hover, model, scale);
    }
    loop {
        let (update, key) = match display::read_input() {
            Some(InputEvent::Key(ESCAPE)) if model.window_menu_open() => {
                previous = model.focus();
                (model.dismiss_window_menu(), false)
            }
            Some(InputEvent::Key(ESCAPE)) if model.launcher_open() => {
                previous = model.focus();
                (model.dismiss_launcher(), false)
            }
            Some(InputEvent::Key(ESCAPE)) if model.settings_open() => {
                previous = model.focus();
                (model.dismiss_settings(), false)
            }
            // A session sends Escape to the focused window and leaves
            // through Apps > Exit to Console. The prototype exits on Escape.
            Some(InputEvent::Key(ESCAPE)) if !model.is_session() => break,
            Some(InputEvent::Navigation(key))
                if model.window_menu_open()
                    || (key == NavigationKey::WindowMenu
                        && !model.launcher_open()
                        && !model.settings_open()) =>
            {
                previous = model.focus();
                (model.window_menu_key(Key::Navigation(key)), false)
            }
            Some(InputEvent::Key(byte)) if model.window_menu_open() => {
                previous = model.focus();
                (model.window_menu_key(Key::Byte(byte)), false)
            }
            Some(InputEvent::Navigation(key))
                if key == NavigationKey::Menu || model.launcher_open() =>
            {
                previous = model.focus();
                (model.launcher_key(Key::Navigation(key)), false)
            }
            Some(InputEvent::Key(byte)) if model.launcher_open() => {
                previous = model.focus();
                (model.launcher_key(Key::Byte(byte)), false)
            }
            Some(InputEvent::Key(byte)) if model.settings_open() => {
                let Some(theme) = model.settings_key(byte) else {
                    continue;
                };
                previous = model.focus();
                (
                    Update {
                        event: Some(Event::ChooseTheme(theme)),
                        ..Update::default()
                    },
                    false,
                )
            }
            Some(InputEvent::Navigation(
                key @ (NavigationKey::LayoutLatin | NavigationKey::LayoutCyrillic),
            )) => {
                let cyrillic = key == NavigationKey::LayoutCyrillic;
                let _ = writeln!(
                    Console,
                    "Desktop: layout {}",
                    if cyrillic { "RU" } else { "EN" }
                );
                (
                    Update {
                        damage: model.set_cyrillic(cyrillic),
                        ..Update::default()
                    },
                    false,
                )
            }
            Some(InputEvent::Navigation(_)) if model.settings_open() => continue,
            Some(InputEvent::Navigation(key)) if key.compositor_only() => {
                previous = model.focus();
                (model.window_shortcut(key), false)
            }
            // Test images fault the server on a grave accent (ADR 0090).
            #[cfg(feature = "desktop-fault-probe")]
            Some(InputEvent::Key(b'`')) => {
                // SAFETY: UD2 raises an invalid-opcode exception; the kernel
                // retires this task and nothing runs after it.
                unsafe { core::arch::asm!("ud2", options(nomem, nostack, noreturn)) }
            }
            #[cfg(feature = "desktop-fault-probe")]
            Some(InputEvent::Key(b'~')) => return DESKTOP_EXIT_RETRY,
            // The QEMU probe can hold the first client's acknowledgement
            // while continuing to composite and route events normally.
            #[cfg(feature = "desktop-fault-probe")]
            Some(InputEvent::Key(b'#'))
                if let Some(client) = clients.as_ref().and_then(|clients| clients[0].as_ref()) =>
            {
                hold_first_ack = !hold_first_ack;
                if !hold_first_ack {
                    client.surface().acknowledge(client.sequence);
                }
                continue;
            }
            Some(InputEvent::Key(byte)) => match clients.as_mut() {
                Some(clients) => {
                    if let Some(focus) = model.focus()
                        && let Some(client) = clients[focus].as_mut()
                    {
                        client.send(focus, ClientEvent::Key(byte));
                    }
                    continue;
                }
                None => (model.key(byte), true),
            },
            Some(InputEvent::Navigation(key)) => {
                if let Some(clients) = clients.as_mut() {
                    if let Some(focus) = model.focus()
                        && let Some(client) = clients[focus].as_mut()
                    {
                        client.send(focus, ClientEvent::Navigation(key));
                    }
                    continue;
                }
                if key != NavigationKey::Delete {
                    continue;
                }
                (model.key(0x7f), true)
            }
            Some(InputEvent::Pointer(packet)) => {
                packets = packets.wrapping_add(1);
                previous = model.focus();
                (model.pointer(packet), false)
            }
            None => {
                // Input is idle: queue held moves, take new frames, then
                // paint what changed.
                for client in clients.iter_mut().flatten().flatten() {
                    client.flush_resize();
                    if client.flush() {
                        client.flush_hover();
                    }
                }
                if let Some(clients) = clients.as_mut() {
                    serve_clipboard(clients, model.focus());
                }
                let presented = clients.as_mut().map_or([None; WINDOWS], |clients| {
                    collect_frames(model, clients, scale, &mut damage, hold_first_ack)
                });
                let mut closed = [false; WINDOWS];
                let mut ended = [None; WINDOWS];
                if let Some(clients) = clients.as_mut() {
                    let previous = model.focus();
                    match collect_finished_clients(
                        model,
                        clients,
                        &mut grab,
                        &mut closed,
                        &mut ended,
                    ) {
                        Ok(update) => damage = damage.union(update),
                        Err(status) => {
                            let _ = writeln!(Console, "Desktop: client teardown failed ({status})");
                            return DESKTOP_EXIT_RETRY;
                        }
                    }
                    if presented.iter().any(Option::is_some) || closed.contains(&true) {
                        update_hover(clients, &mut hover, model, scale);
                    }
                    if previous != model.focus() {
                        route(clients, &mut grab, model, previous, None, scale);
                    }
                }
                damage = damage.union(clock.poll(model));
                for &(window, _) in presented.iter().flatten() {
                    if model.window(window).visibility() == Visibility::Visible {
                        damage = damage.union(model.window(window).frame);
                    }
                }
                let painted = !damage.is_empty();
                painter.draw(model, clients, core::mem::take(&mut damage));
                for (window, frame) in presented.into_iter().flatten() {
                    if !closed[window] {
                        let _ = writeln!(Console, "Desktop: window {} frame {frame}", window + 1);
                    }
                }
                // Report ended packages after their status is on screen.
                for (package, outcome) in ended.into_iter().flatten() {
                    let _ = writeln!(
                        Console,
                        "Desktop: installed app {} ended ({outcome})",
                        model.package_name(package).map_or("", PackageName::text),
                    );
                }
                for (window, did_close) in closed.into_iter().enumerate() {
                    if did_close {
                        report(
                            model,
                            Event::Window {
                                window,
                                action: WindowAction::Closed,
                            },
                        );
                    }
                }
                if !painted && clients.is_some() {
                    display::yield_now();
                }
                continue;
            }
        };
        damage = damage.union(update.damage);
        let mut event = update.event;
        if let Some(Event::ChooseTheme(theme)) = event {
            let saved = (theme == model.theme() && model.theme_status() == ThemeStatus::Saved)
                || display::save_theme(theme).is_ok();
            let status = if saved {
                ThemeStatus::Saved
            } else {
                ThemeStatus::SessionOnly
            };
            damage = damage.union(model.set_theme(theme, status));
        }
        if let Some(clients) = clients.as_mut()
            && let Some(Event::Window { window, action }) = event
        {
            match action {
                WindowAction::Closed => {
                    if let Some(client) = clients[window].take()
                        && let Err(status) = client.close()
                    {
                        let _ = writeln!(
                            Console,
                            "Desktop: window {} teardown failed ({status})",
                            window + 1
                        );
                        return DESKTOP_EXIT_RETRY;
                    }
                }
                WindowAction::Opened => match open_client(model, window, true, notes, scale) {
                    Ok(client) => {
                        clients[window] = Some(client);
                        if matches!(model.window(window).application(), App::Installed(_)) {
                            damage = damage
                                .union(model.set_window_status(window, b"Opening application"));
                        }
                    }
                    Err(reason) => {
                        if matches!(model.window(window).application(), App::Installed(_)) {
                            damage = damage
                                .union(model.set_window_status(window, b"Cannot start package"));
                        } else {
                            damage = damage.union(model.close_window(window));
                            event = None;
                        }
                        let _ = writeln!(
                            Console,
                            "Desktop: window {} launch failed: {reason}",
                            window + 1
                        );
                    }
                },
                _ => {}
            }
        }
        let typed = key && !update.damage.is_empty();
        if update.event.is_some() || typed {
            // Paint before reporting, so the report describes the screen.
            painter.draw(model, clients, core::mem::take(&mut damage));
        }
        if let Some(event) = event {
            report(model, event);
            if event == Event::ExitDesktop {
                break;
            }
            if let Event::Window {
                window,
                action: WindowAction::Closing,
            } = event
                && let Some(client) = clients
                    .as_ref()
                    .and_then(|clients| clients[window].as_ref())
            {
                client.surface().request_close();
            }
        } else if typed && let Some(focus) = model.focus() {
            let text = core::str::from_utf8(model.window(focus).text()).unwrap_or("");
            let _ = writeln!(Console, "Desktop: window {} text \"{text}\"", focus + 1);
        }
        // Route pointer results after reporting them.
        if let Some(clients) = clients.as_mut()
            && !key
        {
            for (window, client) in clients.iter_mut().enumerate() {
                if let Some(client) = client
                    && matches!(client.requested, Layout::Commands(_))
                    && let Some(extent) = desktop::body_extent(model, window, scale)
                {
                    client.resize(extent);
                }
            }
            update_hover(clients, &mut hover, model, scale);
            route(clients, &mut grab, model, previous, event, scale);
        }
    }
    let _ = writeln!(
        Console,
        "Desktop painted: {} repaints, {} damaged pixels, {} framebuffer writes.",
        painter.repaints,
        painter.damaged,
        painter.screen.written()
    );
    let _ = writeln!(Console, "Desktop closed: {packets} pointer packets.");
    0
}

/// Return `None` in the standalone desktop, where buffers cannot be shared.
fn start_clients(
    model: &mut Desktop,
    notes: Option<u64>,
    scale: usize,
) -> Result<Option<Clients>, &'static str> {
    let first = match display::create_buffer(surface::PAGES) {
        Ok(address) => address,
        Err(TASK_DENIED) => return Ok(None),
        Err(_) => return Err("no surface buffer"),
    };
    if notes.is_some() {
        model.enable_notes();
    }
    model.enable_terminal();
    model.enable_files();
    let mut clients: Clients = [const { None }; WINDOWS];
    // An ordinary session starts with an empty workspace. The QEMU probe
    // image keeps the prototype's test client and Notes windows, which its
    // protocol scenarios drive (see the desktop session decision record).
    if !cfg!(feature = "desktop-fault-probe") {
        // The first buffer only proved that this server may share buffers.
        display::destroy_buffer(first).map_err(|_| "buffer cleanup failed")?;
        model.start_session();
        return Ok(Some(clients));
    }
    let focus = model.focus();
    clients[0] = Some(start_client(
        0,
        App::Demo,
        Layout::Raster,
        focus == Some(0),
        notes,
        first,
        None,
    )?);
    clients[1] = Some(open_client(model, 1, focus == Some(1), notes, scale)?);
    Ok(Some(clients))
}

fn open_client(
    model: &Desktop,
    index: usize,
    focused: bool,
    notes: Option<u64>,
    scale: usize,
) -> Result<Client, &'static str> {
    let app = model.window(index).application();
    let layout = match app {
        App::Demo => Layout::Raster,
        App::Notes | App::Terminal | App::Files | App::Installed(_) => {
            Layout::Commands(desktop::body_extent(model, index, scale).ok_or("invalid viewport")?)
        }
    };
    let package = if let App::Installed(slot) = app {
        Some(*model.package_name(slot).ok_or("unknown package")?)
    } else {
        None
    };
    let address = display::create_buffer(surface::PAGES).map_err(|_| "no surface buffer")?;
    start_client(index, app, layout, focused, notes, address, package)
}

#[inline(never)]
fn start_client(
    index: usize,
    app: App,
    layout: Layout,
    focused: bool,
    notes: Option<u64>,
    address: u64,
    package: Option<PackageName>,
) -> Result<Client, &'static str> {
    {
        // SAFETY: The buffer is mapped and owned by this server. This
        // borrowed view ends before any error path can destroy the buffer.
        let surface = unsafe { window::surface_at(address) };
        surface.initialize(layout);
        surface.send_event(ClientEvent::Focus(focused));
    }
    let spawn = match app {
        App::Demo => display::spawn_client(CLIENT_ARGUMENTS[index]),
        App::Notes => notes
            .ok_or(TASK_NOT_FOUND)
            .and_then(|notes| display::spawn(notes, "")),
        App::Terminal => display::spawn_terminal(),
        App::Files => display::spawn_files(),
        App::Installed(_) => display::spawn_package(package.expect("validated package name")),
    };
    let id = match spawn {
        Ok(id) => id,
        Err(status) => {
            let _ = writeln!(Console, "Desktop: client spawn status {status}");
            display::destroy_buffer(address).map_err(|_| "buffer cleanup failed")?;
            return Err("spawn failed");
        }
    };
    let mut client = Client {
        id,
        address,
        completed: None,
        sequence: 0,
        frame: None,
        requested: layout,
        sent: layout,
        dropping: false,
        pending: None,
        hover: None,
        moves: 0,
        clip_seen: 0,
    };
    if display::grant_buffer(id, address).is_err() {
        if matches!(app, App::Installed(_))
            && let Ok(Some(outcome)) = display::poll_client(id)
        {
            client.completed = Some(outcome);
            return Ok(client);
        }
        client.close().map_err(|_| "client cleanup failed")?;
        return Err("grant failed");
    }
    Ok(client)
}

/// Update only the client under the pointer, and clear the previous client
/// when the pointer leaves or a grab starts.
fn update_hover(
    clients: &mut Clients,
    current: &mut Option<(usize, (usize, usize))>,
    model: &Desktop,
    scale: usize,
) {
    let next = model.hovered_surface(scale, |window| clients[window].as_ref()?.pointer_extent());
    if *current == next {
        return;
    }
    if let Some((window, _)) = *current
        && next.is_none_or(|(next_window, _)| window != next_window)
        && let Some(client) = &mut clients[window]
    {
        client.hover = Some(ClientEvent::Leave);
    }
    if let Some((window, (x, y))) = next
        && let Some(client) = &mut clients[window]
    {
        client.hover = Some(ClientEvent::Hover {
            x: x as u16,
            y: y as u16,
        });
    }
    *current = next;
}

/// Tell the clients about a focus change. Send a press on a surface to its
/// client, which the press has just focused, and hold the pointer for that
/// client: send it each new surface pixel under the cursor and the release
/// that ends the press, clamped to its surface (ADR 0092).
fn route(
    clients: &mut Clients,
    grab: &mut Option<SurfaceGrab>,
    model: &Desktop,
    previous: Option<usize>,
    event: Option<Event>,
    scale: usize,
) {
    let focus = model.focus();
    if focus != previous {
        if let Some(previous) = previous
            && let Some(client) = &mut clients[previous]
        {
            client.send(previous, ClientEvent::Focus(false));
        }
        if let Some(focus) = focus
            && !matches!(
                event,
                Some(Event::Window {
                    action: WindowAction::Opened,
                    ..
                })
            )
            && let Some(client) = &mut clients[focus]
        {
            client.send(focus, ClientEvent::Focus(true));
        }
    }
    let (cursor_x, cursor_y) = model.cursor();
    match (event, grab.take()) {
        (
            Some(Event::Press {
                x,
                y,
                target: Target::Body(window),
            }),
            _,
        ) => {
            if let Some(client) = &mut clients[window]
                && let Some(extent) = client.pointer_extent()
                && let Some((held, (column, row))) =
                    SurfaceGrab::press(model, window, x, y, scale, extent)
            {
                let (x, y) = (column as u16, row as u16);
                client.moves = 0;
                client.send(window, ClientEvent::Press { x, y });
                *grab = Some(held);
                let _ = writeln!(
                    Console,
                    "Desktop: window {} surface press at {x},{y}",
                    window + 1
                );
            }
        }
        (Some(Event::Release { x, y, .. }), Some(held)) => {
            let window = held.window();
            let (column, row) = held.release(model, x, y, scale);
            let (x, y) = (column as u16, row as u16);
            let client = clients[window]
                .as_mut()
                .expect("a grabbed client stays open");
            client.send(window, ClientEvent::Release { x, y });
            let _ = writeln!(
                Console,
                "Desktop: window {} surface release at {x},{y} after {} moves",
                window + 1,
                client.moves
            );
        }
        (Some(Event::Wheel { delta }), None) => {
            if let Some((window, (x, y))) =
                model.hovered_surface(scale, |window| clients[window].as_ref()?.pointer_extent())
                && let Some(client) = &mut clients[window]
            {
                let (x, y) = (x as u16, y as u16);
                client.send(window, ClientEvent::Wheel { x, y, delta });
                let _ = writeln!(
                    Console,
                    "Desktop: window {} wheel {delta} at {x},{y}",
                    window + 1
                );
            }
        }
        (_, Some(mut held)) => {
            let window = held.window();
            if let Some(point) = held.motion(model, cursor_x, cursor_y, scale) {
                clients[window]
                    .as_mut()
                    .expect("a grabbed client stays open")
                    .move_to(point);
            }
            *grab = Some(held);
        }
        (_, None) => {}
    }
}

/// Copy each newly presented frame and release its client to draw again.
/// Return the windows that changed with their frame numbers.
fn collect_frames(
    model: &mut Desktop,
    clients: &mut Clients,
    scale: usize,
    damage: &mut Rect,
    hold_first_ack: bool,
) -> [Option<(usize, u32)>; WINDOWS] {
    let mut presented = [None; WINDOWS];
    for (index, client) in clients.iter_mut().enumerate() {
        let Some(client) = client else { continue };
        let surface = client.surface();
        let sequence = surface.presented();
        if sequence == client.sequence {
            continue;
        }
        let copy = surface.copy_frame(client.sent, &FRAMES[index]);
        let options = (client.frame.is_none()
            && copy.is_some()
            && matches!(client.sent, Layout::Commands(_)))
        .then(|| surface.window_options())
        .filter(|&options| options != WindowOptions::default());
        let accepts_close = surface.accepts_close_notification();
        if index != 0 || !hold_first_ack {
            surface.acknowledge(sequence);
        }
        if let Some(frame) = copy {
            if accepts_close {
                model.enable_graceful_close(index);
            }
            if let Some(options) = options {
                *damage = damage.union(model.configure_window(index, options, scale));
                if let Some(extent) = desktop::body_extent(model, index, scale) {
                    client.resize(extent);
                }
                let _ = writeln!(
                    Console,
                    "Desktop: window {} applied startup options",
                    index + 1
                );
            }
            if client
                .frame
                .is_some_and(|old| old.extent() != frame.extent())
            {
                let (width, height) = frame.extent().size();
                let _ = writeln!(
                    Console,
                    "Desktop: window {} surface {width}x{height}",
                    index + 1
                );
            }
            client.frame = Some(frame);
            presented[index] = Some((index, sequence));
        }
        client.sequence = sequence;
    }
    presented
}

fn collect_finished_clients(
    model: &mut Desktop,
    clients: &mut Clients,
    grab: &mut Option<SurfaceGrab>,
    closed: &mut [bool; WINDOWS],
    ended: &mut [Option<(u8, u64)>; WINDOWS],
) -> Result<Rect, u64> {
    let mut damage = Rect::default();
    for (window, slot) in clients.iter_mut().enumerate() {
        let app = model.window(window).application();
        let closing = model.closing(window);
        if !closing && !matches!(app, App::Installed(_)) {
            continue;
        }
        let Some(client) = slot else {
            continue;
        };
        let outcome = match client.completed {
            Some(outcome) => Some(outcome),
            None => display::poll_client(client.id)?,
        };
        let Some(outcome) = outcome else {
            continue;
        };
        display::destroy_buffer(client.address)?;
        let had_frame = client.frame.is_some();
        *slot = None;
        if grab.is_some_and(|held| held.window() == window) {
            *grab = None;
        }
        if closing {
            damage = damage.union(model.close_window(window));
            closed[window] = true;
        } else if let App::Installed(package) = app {
            let text: &[u8] = match (outcome == TASK_EXITED, had_frame) {
                (true, true) => b"Application ended",
                (true, false) => b"No graphical window",
                (false, _) => b"Application failed",
            };
            damage = damage.union(model.set_window_status(window, text));
            ended[window] = Some((package, outcome));
        }
    }
    Ok(damage)
}

/// Polls the platform clock for the taskbar at most once a second.
struct Clock {
    /// Kernel nanoseconds at the last poll.
    checked: Option<u64>,
    reported: bool,
}

impl Clock {
    const INTERVAL: u64 = 1_000_000_000;

    /// Update the taskbar clock when a second has passed since the last
    /// poll. Return the damage to repaint.
    fn poll(&mut self, model: &mut Desktop) -> Rect {
        let now = display::clock_nanoseconds();
        if let (Some(now), Some(checked)) = (now, self.checked)
            && now.wrapping_sub(checked) < Self::INTERVAL
        {
            return Rect::default();
        }
        self.checked = now;
        let time = display::unix_seconds().map(|seconds| {
            let minutes = seconds / 60;
            ((minutes / 60 % 24) as u8, (minutes % 60) as u8)
        });
        let damage = model.set_clock(time);
        // The probe image's scenarios expect an exact list of reports.
        if !self.reported
            && model.is_session()
            && let Some(text) = model.clock_text()
        {
            self.reported = true;
            let text = core::str::from_utf8(&text).unwrap_or("");
            let _ = writeln!(Console, "Desktop: clock {text}");
        }
        damage
    }
}

/// Repaints damage through the off-screen band and counts the work.
struct Painter<'a> {
    screen: &'a mut display::Display,
    band: &'a mut [u32],
    scale: usize,
    repaints: u64,
    /// Screen pixels in all repainted damage.
    damaged: u64,
}

impl Painter<'_> {
    #[inline(never)]
    fn draw(&mut self, model: &Desktop, clients: &Option<Clients>, damage: Rect) {
        let (width, height) = self.screen.dimensions();
        let area = damage.intersect(Rect::new(0, 0, width, height));
        if area.is_empty() {
            return;
        }
        let mut surfaces: [Option<Content<'_>>; WINDOWS] = [None; WINDOWS];
        if let Some(clients) = clients {
            for (index, client) in clients.iter().enumerate() {
                if let Some(client) = client
                    && let Some(frame) = client.frame
                {
                    surfaces[index] = Some(match client.sent {
                        Layout::Raster => Content::Raster(&FRAMES[index]),
                        Layout::Commands(_) => Content::Commands(frame, &FRAMES[index]),
                    });
                }
            }
        }
        let (scale, screen) = (self.scale, &mut *self.screen);
        paint::compose(
            area,
            self.band,
            |band| desktop::render_with(band, model, band.area(), scale, surfaces),
            |band| screen.show(band),
        );
        self.repaints += 1;
        self.damaged += (area.width * area.height) as u64;
    }
}

fn report(model: &Desktop, event: Event) {
    let _ = match event {
        Event::Press {
            x,
            y,
            target: Target::Desktop,
        } => writeln!(Console, "Desktop: press at {x},{y} on the desktop"),
        Event::Press {
            x,
            y,
            target: target @ (Target::Title(window) | Target::Body(window) | Target::Resize(window)),
        } => {
            let part = match target {
                Target::Title(_) => "title",
                Target::Body(_) => "body",
                Target::Resize(_) => "resize grip",
                _ => unreachable!(),
            };
            writeln!(
                Console,
                "Desktop: press at {x},{y} on window {} {part}; focus window {}",
                window + 1,
                model.focus().expect("the pressed window has focus") + 1
            )
        }
        Event::Press { .. } | Event::Wheel { .. } => return,
        Event::Launcher { open } => {
            let state = if open { "opened" } else { "dismissed" };
            writeln!(Console, "Desktop: launcher {state}")
        }
        Event::InstalledApps { page: Some(page) } => {
            writeln!(Console, "Desktop: installed apps page {}", page + 1)
        }
        Event::InstalledApps { page: None } => writeln!(Console, "Desktop: built-in apps"),
        Event::Settings { open } => {
            let state = if open { "opened" } else { "dismissed" };
            writeln!(Console, "Desktop: settings {state}")
        }
        Event::WindowMenu { window, open } => {
            let state = if open { "opened" } else { "dismissed" };
            writeln!(Console, "Desktop: window {} menu {state}", window + 1)
        }
        Event::ChooseTheme(_) => return report_theme(model),
        Event::ExitDesktop => writeln!(Console, "Desktop: exit to console"),
        Event::Window { window, action } => {
            writeln!(Console, "Desktop: window {} {}", window + 1, action.label())
        }
        Event::Release { x, y, moved: None } => writeln!(Console, "Desktop: release at {x},{y}"),
        Event::Release {
            x,
            y,
            moved: Some((window, left, top)),
        } => writeln!(
            Console,
            "Desktop: release at {x},{y}; window {} moved to {left},{top}",
            window + 1
        ),
        Event::Resized {
            window,
            width,
            height,
        } => writeln!(
            Console,
            "Desktop: window {} resized to {width}x{height}",
            window + 1
        ),
    };
}

fn report_theme(model: &Desktop) {
    let status = match model.theme_status() {
        ThemeStatus::Default => "default in use",
        ThemeStatus::Saved => "saved to disk",
        ThemeStatus::SessionOnly => "session only",
    };
    let _ = writeln!(
        Console,
        "Desktop: appearance {} ({status})",
        model.theme().label()
    );
}

/// Client colors: background and text.
const CLIENT_COLORS: [(u32, u32); WINDOWS] = [
    (0x30_50_a0, 0xff_ff_ff),
    (0x80_30_50, 0xff_e0_80),
    (0x22_50_4c, 0xdc_ff_f4),
    (0x5a_40_1c, 0xff_ec_c8),
    (0x3c_2c_6a, 0xe8_dc_ff),
    (0x1c_4a_2a, 0xd8_ff_d8),
    (0x5c_24_24, 0xff_d8_d0),
    (0x24_44_5c, 0xd4_ec_ff),
];
/// The demo clients' startup arguments, by window.
const CLIENT_ARGUMENTS: [&str; WINDOWS] = [
    "client 1", "client 2", "client 3", "client 4", "client 5", "client 6", "client 7", "client 8",
];
const CLIENT_TEXT: usize = 15;
/// Rows of the bar a focused client draws along its bottom edge.
const FOCUS_BAR: usize = 2;

#[inline(never)]
fn client(number: &str) -> u64 {
    let index = match number.parse::<usize>() {
        Ok(number @ 1..=WINDOWS) => number - 1,
        _ => return 2,
    };
    #[cfg(feature = "desktop-fault-probe")]
    if index == 0 && !theme_access_denied() {
        return 1;
    }
    window::run(&mut TestClient {
        index,
        text: [0; CLIENT_TEXT],
        length: 0,
        focused: false,
        mark: None,
        trail: Trail::new(),
        release: None,
    })
}

#[cfg(feature = "desktop-fault-probe")]
#[inline(never)]
fn theme_access_denied() -> bool {
    use nova_abi::desktop_apps::PackageName;
    use nova_abi::desktop_settings::Theme;

    if display::load_theme() != Err(TASK_DENIED)
        || display::save_theme(Theme::Contrast) != Err(TASK_DENIED)
    {
        return false;
    }
    let _ = writeln!(Console, "Desktop client: theme load and save denied.");
    if display::installed_apps().err() != Some(TASK_DENIED)
        || display::spawn_package(PackageName::new("unregistered").expect("valid package name"))
            != Err(TASK_DENIED)
    {
        return false;
    }
    let _ = writeln!(Console, "Desktop client: package list and launch denied.");
    true
}

/// What a test client shows.
struct TestClient {
    index: usize,
    text: [u8; CLIENT_TEXT],
    length: usize,
    focused: bool,
    /// The surface pixel of the last press.
    mark: Option<(usize, usize)>,
    /// The pixels crossed by drags on the surface.
    trail: Trail,
    /// The surface pixel of the last release.
    release: Option<(usize, usize)>,
}

impl Application for TestClient {
    fn event(&mut self, event: ClientEvent) -> bool {
        match event {
            // QEMU's probe checks that the desktop survives a client fault.
            #[cfg(feature = "desktop-fault-probe")]
            ClientEvent::Key(b'!') => {
                // SAFETY: UD2 raises an invalid-opcode exception; the kernel
                // retires this task and nothing runs after it.
                unsafe { core::arch::asm!("ud2", options(nomem, nostack, noreturn)) }
            }
            // This test client advertises the feature but keeps running after
            // a request, so QEMU can verify the operator's force-close path.
            #[cfg(feature = "desktop-fault-probe")]
            ClientEvent::Key(b'@') if self.index == 0 => {
                return window::open()
                    .is_ok_and(|(surface, _)| surface.accept_close_notification());
            }
            ClientEvent::Key(8 | 0x7f) | ClientEvent::Navigation(NavigationKey::Delete)
                if self.length != 0 =>
            {
                self.length -= 1;
            }
            ClientEvent::Key(byte @ b' '..=b'~') if self.length < CLIENT_TEXT => {
                self.text[self.length] = byte;
                self.length += 1;
            }
            ClientEvent::Focus(focused) => self.focused = focused,
            ClientEvent::Press { x, y } => {
                let point = (usize::from(x), usize::from(y));
                self.mark = Some(point);
                self.trail.press(point.0, point.1);
            }
            ClientEvent::Move { x, y } => self.trail.extend(usize::from(x), usize::from(y)),
            ClientEvent::Release { x, y } => {
                let point = (usize::from(x), usize::from(y));
                self.release = Some(point);
                self.trail.release(point.0, point.1);
            }
            _ => return false,
        }
        true
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let (background, foreground) = CLIENT_COLORS[self.index];
        canvas.fill_rect(0, 0, surface::WIDTH, surface::HEIGHT, background);
        let label = [
            b'C',
            b'L',
            b'I',
            b'E',
            b'N',
            b'T',
            b' ',
            b'1' + self.index as u8,
        ];
        draw_text(canvas, 4, 4, 1, foreground, &label);
        draw_text(canvas, 4, 16, 1, foreground, &self.text[..self.length]);
        if self.focused {
            canvas.fill_rect(
                0,
                surface::HEIGHT - FOCUS_BAR,
                surface::WIDTH,
                FOCUS_BAR,
                foreground,
            );
        }
        for y in 0..surface::HEIGHT {
            for x in (0..surface::WIDTH).filter(|&x| self.trail.contains(x, y)) {
                canvas.fill_rect(x, y, 1, 1, foreground);
            }
        }
        // 3 by 3 squares centered on the press and the release, clipped by
        // the canvas.
        for (x, y) in self.mark.into_iter().chain(self.release) {
            canvas.fill_rect(x.saturating_sub(1), y.saturating_sub(1), 3, 3, foreground);
        }
        #[cfg(feature = "desktop-fault-probe")]
        if self.index == 0 {
            match &self.text[..self.length] {
                b"ab" => {
                    let _ = writeln!(Console, "Desktop probe: client prepared ab");
                }
                b"abc" => {
                    let _ = writeln!(Console, "Desktop probe: client prepared abc");
                }
                _ => {}
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
