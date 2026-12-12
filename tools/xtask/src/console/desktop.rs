//! Milestones 084 and 085: drive the user-space desktop with QEMU's PS/2
//! mouse and keyboard through the monitor, check the display grant, the
//! serial reports and the pixels.

use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nova_abi::{
    desktop::{self, App, Control, Desktop, Rect, Target, WindowMenuItem},
    desktop_apps::InstalledApps,
    desktop_settings::{self, Theme},
    file_browser::{self, Action, PADDING, ROW_HEIGHT},
    glyphs::glyph,
    keyboard::{Key, NavigationKey},
    package::Version,
    pointer::{LEFT, Packet, RIGHT},
    storage::data::{Kind, Volume},
    surface::{Extent, WindowOptions, WindowTitle},
    widgets::CELL_WIDTH,
};

use super::{Guest, SHELL_PROMPT, Scratch};
use crate::{Result, artifact, package, qemu, release, storage, vfs_disk};

const ACCENT: [u8; 3] = [0x64, 0xe8, 0xbc];
const MUTED: [u8; 3] = [0xad, 0xbe, 0xd2];
const BODY: [u8; 3] = [0xe6, 0xec, 0xf2];
const DESK: [u8; 3] = [0x20, 0x30, 0x40];
const BORDER: [u8; 3] = [0x05, 0x08, 0x0c];
const CONSOLE: [u8; 3] = [0x10, 0x18, 0x24];
/// Selected text's background in the Terminal and the Files editor.
/// Notes' selection colour (user/src/notes.rs).
const NOTES_SELECTION: [u8; 3] = [0xc0, 0x70, 0x90];
const SELECTION: [u8; 3] = [0x35, 0x61, 0x69];

/// The layout the desktop reports when it opens.
struct Layout {
    screen: (i64, i64),
    cursor: (i64, i64),
    first: (i64, i64),
    second: (i64, i64),
    size: (i64, i64),
    title: i64,
}

pub fn test(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-terminal-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    window_data_disk(&backing)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop", true)?;
    guest.prompt(1)?;
    // The console discards mouse bytes without losing keys.
    guest.send(b"mouse_move 7 -5\nmouse_button 1\nmouse_button 0\n")?;
    type_line(&mut guest, "run shell")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    type_line(&mut guest, "run notes.elf")?;
    let trace = guest.prompt_text(SHELL_PROMPT, 2)?;
    if !trace.contains("Program returned an error. Status 0x0000000000000003") {
        return Err("the window application did not report a missing surface grant".into());
    }
    // Without the grant, the desktop cannot attach the display.
    type_line(&mut guest, "run desktop.elf")?;
    let trace = guest.prompt_text(SHELL_PROMPT, 3)?;
    if !trace.contains("\nDisplay access denied.\r\n") || trace.contains("Display attach:") {
        return Err(format!(
            "an ungranted desktop reached the display. See {}",
            guest.log.display()
        )
        .into());
    }
    type_line(&mut guest, "run-desktop desktop.elf")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 1)?;
    let attach = format!("Display attach: task=2 address=0x{:x}", 1_u64 << 39);
    if !trace.contains(&attach) {
        return Err(format!(
            "the desktop did not attach the display. See {}",
            guest.log.display()
        )
        .into());
    }
    let layout = parse_layout(&trace)?;
    let (a, b) = layout.first;
    let (c, d) = layout.second;
    let (w, h) = layout.size;
    let t = layout.title;
    let scale = t / 12;
    let mut reports = vec!["Desktop: appearance Default (default in use)\r\n".to_owned()];

    // Grab the second window's title bar.
    let grab = (c + 30, d + t / 2);
    let mut cursor = layout.cursor;
    move_to(&mut guest, &mut cursor, grab)?;
    guest.send(b"mouse_button 1\n")?;
    expect(
        &mut guest,
        &mut reports,
        &format!(
            "Desktop: press at {},{} on window 2 title; focus window 2\r\n",
            grab.0, grab.1
        ),
    )?;
    // Drag it so its title bar lies across the first window's body.
    let corner = (a + w / 2, b + h / 2);
    move_to(&mut guest, &mut cursor, (corner.0 + 30, corner.1 + t / 2))?;
    guest.send(b"mouse_button 0\n")?;
    expect(
        &mut guest,
        &mut reports,
        &format!(
            "Desktop: release at {},{}; window 2 moved to {},{}\r\n",
            cursor.0, cursor.1, corner.0, corner.1
        ),
    )?;
    for text in ["n", "no", "nov", "nova"] {
        guest.keys(&[&text[text.len() - 1..]])?;
        expect(
            &mut guest,
            &mut reports,
            &format!("Desktop: window 2 text \"{text}\"\r\n"),
        )?;
    }
    let dragged = disk.with_extension("desktop-dragged.ppm");
    capture(&mut guest, &dragged)?;

    // Press the first window's body where the second does not cover it.
    let body = (a + w / 4, b + 3 * h / 4);
    move_to(&mut guest, &mut cursor, body)?;
    guest.send(b"mouse_button 1\n")?;
    expect(
        &mut guest,
        &mut reports,
        &format!(
            "Desktop: press at {},{} on window 1 body; focus window 1\r\n",
            body.0, body.1
        ),
    )?;
    guest.send(b"mouse_button 0\n")?;
    expect(
        &mut guest,
        &mut reports,
        &format!("Desktop: release at {},{}\r\n", body.0, body.1),
    )?;
    let raised = disk.with_extension("desktop-raised.ppm");
    capture(&mut guest, &raised)?;

    guest.keys(&["esc"])?;
    let trace = guest.prompt_text(SHELL_PROMPT, 4)?;
    let closed = trace
        .lines()
        .find_map(|line| line.strip_prefix("Desktop closed: "))
        .ok_or("the desktop did not close")?;
    let packets: u32 = closed
        .strip_suffix(" pointer packets.")
        .ok_or("unexpected desktop summary")?
        .parse()?;
    if !trace.contains("Display release: task=2") {
        return Err("the display grant was not released".into());
    }
    check_painted(&trace)?;
    if packets < 4 {
        return Err("the desktop counted too few pointer packets".into());
    }
    let reported: Vec<_> = trace
        .lines()
        .filter(|line| line.starts_with("Desktop: ") && !line.ends_with("Escape closes."))
        .collect();
    if reported
        != reports
            .iter()
            .map(|line| line.trim_end())
            .collect::<Vec<_>>()
    {
        return Err(format!(
            "the desktop reported unexpected events. See {}",
            guest.log.display()
        )
        .into());
    }
    let restored = disk.with_extension("desktop-console.ppm");
    capture(&mut guest, &restored)?;
    type_line(&mut guest, "exit")?;
    guest.prompt(2)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(75);
    let (clients, dragged_surface, isolated) = test_clients(&mut guest, disk)?;
    // Three desktop runs follow; give them their own time.
    guest.deadline = std::time::Instant::now() + Duration::from_secs(90);
    test_restart(&mut guest)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(60);
    test_window_controls(&mut guest, disk)?;
    // Eight clients start and five close again.
    guest.deadline = std::time::Instant::now() + Duration::from_secs(120);
    test_launcher(&mut guest, disk)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(65);
    test_responsive_notes(&mut guest, disk)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(85);
    test_terminal(&mut guest, disk)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(45);
    test_back_buffer(&mut guest, disk)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(45);
    test_force_close(&mut guest, disk)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(55);
    test_window_snap(&mut guest, disk)?;
    type_line(&mut guest, "halt")?;
    guest.exit(59)?;
    check_clients(&clients, &isolated, &layout)?;
    check_drag(&dragged_surface, &layout)?;

    // A point on the second window's title bar, above its label, that lies
    // over the first window's body.
    let overlap = (corner.0 + w / 4, corner.1 + scale);
    let first_title = (a + w - 2 * scale, b + scale);
    let second_title = (corner.0 + w - 2 * scale, corner.1 + scale);
    check(
        &dragged,
        &[
            (
                overlap,
                ACCENT,
                "the dragged window's title over the first window",
            ),
            (first_title, MUTED, "the unfocused first title bar"),
            ((2, 2), DESK, "the desktop background"),
            (
                (c + w - 4 * scale, d + h - 4 * scale),
                DESK,
                "the vacated area of the dragged window",
            ),
        ],
    )?;
    // The console starts each line in this strip. While the desktop holds the
    // display, the console must not draw its reports there.
    check_region(
        &dragged,
        (16, 16, 28, layout.screen.1 - layout.title),
        DESK,
        "the desktop beside the suspended console",
    )?;
    check(
        &raised,
        &[
            (overlap, BODY, "the raised first window's body"),
            (first_title, ACCENT, "the focused first title bar"),
            (second_title, MUTED, "the unfocused second title bar"),
        ],
    )?;
    check(
        &restored,
        &[
            ((0, 0), ACCENT, "the console accent"),
            ((2, 8), CONSOLE, "the console margin"),
            (
                (layout.screen.0 - 8, layout.screen.1 - 8),
                CONSOLE,
                "the console's lower margin",
            ),
        ],
    )?;
    test_files(disk)?;
    test_settings(disk)?;
    test_recovery(disk)?;
    test_apps(disk)
}

fn parse_layout(trace: &str) -> Result<Layout> {
    let line = trace
        .lines()
        .find(|line| line.starts_with("Desktop: ") && line.ends_with("Escape closes."))
        .ok_or("missing desktop layout")?;
    // Each value follows its key: "cursor X,Y window 1 X,Y window 2 X,Y
    // size WxH title T".
    let words: Vec<&str> = line.split([' ', '.']).collect();
    let value = |key: &str| -> Result<&str> {
        let position = words
            .iter()
            .position(|word| *word == key)
            .ok_or("missing desktop layout field")?;
        Ok(words
            .get(position + 1)
            .ok_or("missing desktop layout value")?)
    };
    let pair = |key: &str, separator: char| -> Result<(i64, i64)> {
        let (x, y) = value(key)?
            .split_once(separator)
            .ok_or("invalid desktop layout pair")?;
        Ok((x.parse()?, y.parse()?))
    };
    let screen = words
        .get(1)
        .and_then(|size| size.split_once('x'))
        .ok_or("missing desktop screen size")?;
    Ok(Layout {
        screen: (screen.0.parse()?, screen.1.parse()?),
        cursor: pair("cursor", ',')?,
        first: pair("1", ',')?,
        second: pair("2", ',')?,
        size: pair("size", 'x')?,
        title: value("title")?.parse()?,
    })
}

const CLIENT_BACKGROUNDS: [[u8; 3]; 2] = [[0x30, 0x50, 0xa0], [0x80, 0x30, 0x50]];
const NOTES_HOVER: [u8; 3] = [0xa0, 0x42, 0x65];
const CLIENT_TEXT: [[u8; 3]; 2] = [[0xff, 0xff, 0xff], [0xff, 0xe0, 0x80]];

fn test_back_buffer(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 12)?;
    let layout = parse_layout(
        trace
            .rsplit_once("Starting desktop.")
            .ok_or("the desktop did not start for the back-buffer probe")?
            .1,
    )?;
    wait_for(guest, "Desktop: window 1 frame 1\r\n")?;
    let (left, top) = layout.first;
    let mut cursor = layout.cursor;
    click_at(guest, &mut cursor, (left + layout.size.0 / 3, top + 6))?;
    wait_for(guest, "Desktop: window 1 frame 2\r\n")?;
    guest.keys(&["shift-3", "a"])?;
    wait_for(guest, "Desktop: window 1 frame 3\r\n")?;
    guest.keys(&["b"])?;
    wait_for(guest, "Desktop probe: client prepared ab\r\n")?;
    guest.keys(&["c"])?;
    wait_for(guest, "Desktop probe: client prepared abc\r\n")?;

    let scale = layout.title / 12;
    let start = (left + 5 * scale, top + layout.title + 16 * scale);
    let held = disk.with_extension("desktop-back-buffer-held.ppm");
    capture(guest, &held)?;
    check_gui_text(
        &held,
        start,
        scale,
        b"a  ",
        CLIENT_TEXT[0],
        CLIENT_BACKGROUNDS[0],
    )?;

    guest.keys(&["shift-3"])?;
    wait_for(guest, "Desktop: window 1 frame 4\r\n")?;
    let latest = disk.with_extension("desktop-back-buffer-latest.ppm");
    capture(guest, &latest)?;
    check_gui_text(
        &latest,
        start,
        scale,
        b"abc",
        CLIENT_TEXT[0],
        CLIENT_BACKGROUNDS[0],
    )?;
    guest.keys(&["esc"])?;
    let trace = guest.prompt(10)?;
    let closed = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing back-buffer probe trace")?
        .1;
    if closed.contains("Desktop: window 1 frame 5") || !closed.contains("Desktop closed.") {
        return Err(
            "the desktop published more than the latest buffered frame or failed to close".into(),
        );
    }
    Ok(())
}

fn test_force_close(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 13)?;
    let layout = parse_layout(
        trace
            .rsplit_once("Starting desktop.")
            .ok_or("the desktop did not start for the close probe")?
            .1,
    )?;
    let (model, mut cursor) = settings_scene(&layout)?;
    wait_for(guest, "Desktop: window 1 frame 1\r\n")?;
    let (left, top) = layout.first;
    click_at(guest, &mut cursor, (left + layout.size.0 / 3, top + 6))?;
    wait_for(guest, "Desktop: window 1 frame 2\r\n")?;
    guest.keys(&["shift-2"])?;
    wait_for(guest, "Desktop: window 1 frame 3\r\n")?;

    let close = center(model.control(0, Control::Close));
    click_at(guest, &mut cursor, close)?;
    wait_for(guest, "Desktop: window 1 closing\r\n")?;
    let scale = layout.title / 12;
    let pending = disk.with_extension("desktop-close-pending.ppm");
    capture(guest, &pending)?;
    check_gui_text(
        &pending,
        (left + 4 * scale, top + (layout.title - 7 * scale + 1) / 2),
        scale,
        b"Closing - click X to force",
        CONSOLE,
        ACCENT,
    )?;
    let trace = guest.trace()?;
    let after_request = trace
        .rsplit_once("Desktop: window 1 closing")
        .ok_or("missing close request")?
        .1;
    if after_request.contains("Desktop client collected: id=3")
        || after_request.contains("Desktop: window 1 closed")
    {
        return Err("the first close click collected the unresponsive client".into());
    }
    guest.keys(&["alt-f4"])?;
    wait_for(guest, "Desktop client collected: id=3")?;
    wait_for(guest, "Desktop: window 1 closed\r\n")?;
    click_at(guest, &mut cursor, center(model.task_button(0)))?;
    wait_for(guest, "Task spawn: id=5 executable=0 ")?;
    wait_for(guest, "Desktop: window 1 opened\r\n")?;
    guest.keys(&["esc"])?;
    guest.prompt(11)?;
    Ok(())
}

fn test_window_snap(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 14)?;
    let layout = parse_layout(
        trace
            .rsplit_once("Starting desktop.")
            .ok_or("the desktop did not start for the window placement probe")?
            .1,
    )?;
    wait_for(guest, "Desktop: window 2 frame 1\r\n")?;
    guest.keys(&["s", "n", "a", "p"])?;

    let (width, height) = layout.screen;
    let scale = layout.title / 12;
    let half = width / 2;
    let side = layout.size.0 / 4;
    let title_y = 3 * scale;
    let mut cursor = layout.cursor;
    let drag = |guest: &mut Guest, cursor: &mut (i64, i64), (x, y), end| -> Result<()> {
        move_to(guest, cursor, (x, y))?;
        guest.send(b"mouse_button 1\n")?;
        wait_for(
            guest,
            &format!("Desktop: press at {x},{y} on window 2 title; focus window 2\r\n"),
        )?;
        move_to(guest, cursor, end)
    };
    let note_at = |path: &Path, left, top| {
        check_gui_text(
            path,
            (left + 5 * scale, top + layout.title + 16 * scale),
            scale,
            b"snap",
            CLIENT_TEXT[1],
            CLIENT_BACKGROUNDS[1],
        )
    };
    drag(
        guest,
        &mut cursor,
        (layout.second.0 + side, layout.second.1 + title_y),
        (2, height / 3),
    )?;
    settle(guest)?;
    let preview = disk.with_extension("desktop-snap-preview.ppm");
    capture(guest, &preview)?;
    check(
        &preview,
        &[
            ((100, 0), [0xff; 3], "the top edge of the placement outline"),
            (
                (half - 1, 100),
                [0xff; 3],
                "the right edge of the placement outline",
            ),
            (
                (80, 40),
                DESK,
                "the work area inside the outline before release",
            ),
        ],
    )?;
    guest.send(b"mouse_button 0\n")?;
    wait_for(guest, "Desktop: window 2 snapped left\r\n")?;
    let height_in_cells = (height - 2 * layout.title) / scale - 1;
    let extent = format!(
        "Desktop: window 2 surface {}x{height_in_cells}\r\n",
        half / scale - 2
    );
    wait_after(guest, &extent, 1, "Desktop: window 2 frame ")?;
    let left = disk.with_extension("desktop-snap-left.ppm");
    capture(guest, &left)?;
    note_at(&left, 0, 0)?;
    check(
        &left,
        &[
            (
                (half - 2 * scale, scale),
                ACCENT,
                "the left title fills the half-window",
            ),
            (
                (half + 20 * scale, scale),
                DESK,
                "the other half stays clear",
            ),
        ],
    )?;

    drag(
        guest,
        &mut cursor,
        (half / 4, title_y),
        (width - 2, height / 3),
    )?;
    guest.send(b"mouse_button 0\n")?;
    wait_for(guest, "Desktop: window 2 snapped right\r\n")?;
    settle(guest)?;
    let right = disk.with_extension("desktop-snap-right.ppm");
    capture(guest, &right)?;
    note_at(&right, half, 0)?;
    check(
        &right,
        &[((100, 1), DESK, "the left edge is clear after re-tiling")],
    )?;

    let offset = (width - half) / 4;
    let destination = (width * 3 / 8, height / 2);
    drag(guest, &mut cursor, (half + offset, title_y), destination)?;
    guest.send(b"mouse_button 0\n")?;
    let detached_left = destination.0 - offset * layout.size.0 / (width - half);
    let detached_top = destination.1 - title_y;
    wait_for(
        guest,
        &format!(
            "Desktop: release at {},{}; window 2 moved to {detached_left},{detached_top}\r\n",
            destination.0, destination.1,
        ),
    )?;
    settle(guest)?;
    let detached = disk.with_extension("desktop-snap-detached.ppm");
    capture(guest, &detached)?;
    note_at(&detached, detached_left, detached_top)?;
    check(
        &detached,
        &[
            (
                (
                    detached_left + layout.size.0 - 2 * scale,
                    detached_top + scale,
                ),
                ACCENT,
                "the restored title width",
            ),
            (
                (
                    detached_left + layout.size.0 + 3 * scale,
                    detached_top + scale,
                ),
                DESK,
                "just beyond the restored title",
            ),
            ((width - 30 * scale, 80), DESK, "the vacated right tile"),
        ],
    )?;

    drag(
        guest,
        &mut cursor,
        (detached_left + side, detached_top + title_y),
        (half, 2),
    )?;
    guest.send(b"mouse_button 0\n")?;
    wait_for(guest, "Desktop: window 2 maximized\r\n")?;
    let full = format!(
        "Desktop: window 2 surface {}x{height_in_cells}\r\n",
        width / scale - 2
    );
    wait_after(guest, &full, 1, "Desktop: window 2 frame ")?;
    let maximized = disk.with_extension("desktop-snap-top.ppm");
    capture(guest, &maximized)?;
    note_at(&maximized, 0, 0)?;
    check(
        &maximized,
        &[
            (
                (width - 6 * scale, scale),
                ACCENT,
                "the title spans the work area",
            ),
            (
                (width - 2 * scale, height - 2 * scale),
                CONSOLE,
                "the taskbar remains below the window",
            ),
        ],
    )?;
    guest.keys(&["esc"])?;
    guest.prompt(12)?;
    Ok(())
}

/// Milestones 086 and 087: run the desktop server with two clients from the
/// boot console. Type into the second client, focus the first, make it
/// fault, then press on the second client's surface and type into it again.
/// Return the captures before and after the fault.
fn test_clients(guest: &mut Guest, disk: &Path) -> Result<(PathBuf, PathBuf, PathBuf)> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 2).map_err(|_| {
        format!(
            "the desktop with clients did not open. See {}",
            guest.log.display()
        )
    })?;
    let opened = trace
        .rsplit_once("Starting desktop.")
        .ok_or("the desktop program did not start")?
        .1;
    let layout = parse_layout(opened)?;
    for window in 1..=2 {
        wait_for(guest, &format!("Desktop: window {window} frame 1\r\n"))?;
    }
    // The second window has focus: its client receives the keys.
    for (key, frame) in [("h", 2), ("i", 3)] {
        guest.keys(&[key])?;
        wait_for(guest, &format!("Desktop: window 2 frame {frame}\r\n"))?;
    }
    settle(guest)?;
    let clients = disk.with_extension("desktop-clients.ppm");
    capture(guest, &clients)?;

    // Focus the first window and make its client fault.
    let (a, b) = layout.first;
    let (c, d) = layout.second;
    let (w, h) = layout.size;
    let mut cursor = layout.cursor;
    let first = (a + w / 4, b + 3 * h / 4);
    move_to(guest, &mut cursor, first)?;
    guest.send(b"mouse_button 1\nmouse_button 0\n")?;
    wait_for(
        guest,
        &format!("Desktop: release at {},{}\r\n", first.0, first.1),
    )?;
    // The first client draws its focus bar before it faults.
    wait_for(guest, "Desktop: window 1 frame 2\r\n")?;
    // Drag across the first client's surface from pixel 10,30 to 40,30 and
    // 40,10, then off its right edge, and release there.
    let scale = layout.title / 12;
    let pixel = |(x, y): (i64, i64)| (a + scale + x * scale + 1, b + layout.title + y * scale + 1);
    move_to(guest, &mut cursor, pixel((10, 30)))?;
    guest.send(b"mouse_button 1\n")?;
    wait_for(guest, "Desktop: window 1 surface press at 10,30\r\n")?;
    for point in [(40, 30), (40, 10), (120, 10)] {
        move_to(guest, &mut cursor, pixel(point))?;
    }
    guest.send(b"mouse_button 0\n")?;
    wait_for(guest, "Desktop: window 1 surface release at 95,10 after ")?;
    settle(guest)?;
    let dragged = disk.with_extension("desktop-drag.ppm");
    capture(guest, &dragged)?;
    guest.keys(&["shift-1"])?;
    wait_for(guest, " faulted\n")?;
    wait_for(guest, "Buffer release: ")?;
    // The desktop and the other client keep working. Press on the second
    // client's surface below the editable rows at pixel 60,35.
    let second = (
        c + scale + 60 * scale + 1,
        d + layout.title + 35 * scale + 1,
    );
    move_to(guest, &mut cursor, second)?;
    guest.send(b"mouse_button 1\nmouse_button 0\n")?;
    wait_for(
        guest,
        &format!(
            "Desktop: press at {},{} on window 2 body; focus window 2\r\n",
            second.0, second.1
        ),
    )?;
    wait_for(guest, "Desktop: window 2 surface press at 60,35\r\n")?;
    wait_for(
        guest,
        &format!("Desktop: release at {},{}\r\n", second.0, second.1),
    )?;
    // Notes keeps a second line: Enter moves to it.
    guest.keys(&["x", "ret", "o", "k"])?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let isolated = disk.with_extension("desktop-isolated.ppm");
    capture(guest, &isolated)?;
    test_resize(guest, disk, &layout, &mut cursor, &clients)?;
    test_hover(guest, disk, &layout, &mut cursor)?;
    test_notes_editing(guest, disk, &layout, &mut cursor)?;
    guest.keys(&["esc"])?;
    let trace = guest.prompt(3)?;
    let closed = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?
        .1;
    for line in [
        "Display release: task=5",
        "Buffer destroy: ",
        "Task cancel: ",
        "\r\nDesktop closed.\r\n",
    ] {
        if !closed.contains(line) {
            return Err(format!(
                "the desktop did not close cleanly: missing {line:?}. See {}",
                guest.log.display()
            )
            .into());
        }
    }
    check_painted(closed)?;
    // The session's init starts the server (docs/adr/kernel-desktop-session-init.md).
    // Window 2 runs the notes application, catalog entry 3, with the window
    // library; window 1 runs a test client from the server's own image.
    if closed.matches("Task spawn: ").count() != 3
        || !closed.contains("Task spawn: id=2 executable=0 ")
        || !closed.contains("Task spawn: id=3 executable=0 ")
        || !closed.contains("Task spawn: id=4 executable=3 ")
    {
        return Err(format!(
            "the desktop did not start a test client and notes.elf. See {}",
            guest.log.display()
        )
        .into());
    }
    if closed.contains("dropped an event") {
        return Err("the desktop dropped an event".into());
    }
    // Only the presses on a surface reach a client, and each grab ends with
    // its release.
    let drag = closed
        .split_once("Desktop: window 1 surface release at 95,10 after ")
        .and_then(|(_, rest)| rest.split_once(" moves"))
        .and_then(|(moves, _)| moves.parse::<u32>().ok())
        .ok_or("the drag reported no move count")?;
    if !(1..=60).contains(&drag) {
        return Err(format!("the drag queued {drag} moves").into());
    }
    if closed.matches("surface press at").count() != 3
        || closed.matches("surface release at").count() != 3
        || !closed.contains("Desktop: window 2 surface release at 60,35 after 0 moves")
        || !closed.contains("Desktop: window 2 surface release at 10,27 after 0 moves")
    {
        return Err(format!(
            "the desktop routed other presses to a client. See {}",
            guest.log.display()
        )
        .into());
    }
    Ok((clients, dragged, isolated))
}

/// Shrink the live notes window, verify both the clipped surface and the
/// repainted desktop, then restore its size and verify the same note.
fn test_resize(
    guest: &mut Guest,
    disk: &Path,
    layout: &Layout,
    cursor: &mut (i64, i64),
    clients: &Path,
) -> Result<()> {
    let (left, top) = layout.second;
    let scale = layout.title / 12;
    let original = layout.size;
    let small = (36 * scale, 25 * scale);
    let corner = |(width, height)| (left + width - 2, top + height - 2);
    let drag = |guest: &mut Guest, cursor: &mut _, from, to: (i64, i64)| -> Result<()> {
        let (x, y) = corner(from);
        move_to(guest, cursor, (x, y))?;
        guest.send(b"mouse_button 1\n")?;
        wait_for(
            guest,
            &format!("Desktop: press at {x},{y} on window 2 resize grip; focus window 2\r\n"),
        )?;
        move_to(guest, cursor, corner(to))?;
        guest.send(b"mouse_button 0\n")?;
        wait_for(
            guest,
            &format!("Desktop: window 2 resized to {}x{}\r\n", to.0, to.1),
        )?;
        Ok(())
    };
    drag(guest, cursor, original, small)?;
    // The pointer sits on the resized corner. Move it away before checking pixels.
    move_to(guest, cursor, (20, 20))?;
    settle(guest)?;
    let resized = disk.with_extension("desktop-small-window.ppm");
    capture(guest, &resized)?;
    check(
        &resized,
        &[
            (
                (left + 5 * scale, top + layout.title + 4 * scale),
                CLIENT_TEXT[1],
                "the notes label after shrinking",
            ),
            (
                (left + small.0 - 6 * scale, top + small.1 - 6 * scale),
                MUTED,
                "the resized grip",
            ),
            (
                (left + original.0 - 8 * scale, top + original.1 - 8 * scale),
                DESK,
                "the vacated window area",
            ),
            (
                (left + 5 * scale, top + small.1 - 1),
                BORDER,
                "the clipped client surface",
            ),
        ],
    )?;

    drag(guest, cursor, small, original)?;
    move_to(guest, cursor, (20, 20))?;
    settle(guest)?;
    let restored = disk.with_extension("desktop-restored-window.ppm");
    capture(guest, &restored)?;
    check_clients(clients, &restored, layout)
}

/// Show that ordinary movement highlights exactly the row underneath the
/// pointer, then clears the preview on leaving the client surface.
fn test_hover(
    guest: &mut Guest,
    disk: &Path,
    layout: &Layout,
    cursor: &mut (i64, i64),
) -> Result<()> {
    let scale = layout.title / 12;
    let (left, top) = layout.second;
    let pixel = |x, y| (left + scale + x * scale, top + layout.title + y * scale);
    for selected in [Some(0), Some(1), None] {
        let destination = match selected {
            Some(0) => pixel(60, 19),
            Some(1) => pixel(60, 29),
            _ => (left + 30 * scale, top + 2 * scale),
        };
        move_to(guest, cursor, destination)?;
        settle(guest)?;
        let capture_path = disk.with_extension(match selected {
            Some(0) => "desktop-hover-first.ppm",
            Some(1) => "desktop-hover-second.ppm",
            _ => "desktop-hover-left.ppm",
        });
        capture(guest, &capture_path)?;
        let color = |row| {
            if selected == Some(row) {
                NOTES_HOVER
            } else {
                CLIENT_BACKGROUNDS[1]
            }
        };
        check(
            &capture_path,
            &[
                (pixel(80, 19), color(0), "the first notes row"),
                (pixel(80, 29), color(1), "the second notes row"),
            ],
        )?;
    }
    Ok(())
}

/// Place the caret between the two existing letters of "ok", insert x and
/// remove it again. Captures prove that the trailing k survives both edits.
fn test_notes_editing(
    guest: &mut Guest,
    disk: &Path,
    layout: &Layout,
    cursor: &mut (i64, i64),
) -> Result<()> {
    let scale = layout.title / 12;
    let (left, top) = layout.second;
    let pixel = |x, y| (left + scale + x * scale, top + layout.title + y * scale);
    let (foreground, background) = (CLIENT_TEXT[1], CLIENT_BACKGROUNDS[1]);
    move_to(guest, cursor, pixel(10, 27))?;
    guest.send(b"mouse_button 1\nmouse_button 0\n")?;
    wait_for(
        guest,
        "Desktop: window 2 surface release at 10,27 after 0 moves\r\n",
    )?;
    move_to(guest, cursor, (left + 30 * scale, top + 2 * scale))?;
    settle(guest)?;
    let placed = disk.with_extension("desktop-notes-caret.ppm");
    capture(guest, &placed)?;
    check(
        &placed,
        &[(pixel(9, 27), foreground, "the caret between o and k")],
    )?;

    guest.keys(&["x"])?;
    settle(guest)?;
    let inserted = disk.with_extension("desktop-notes-inserted.ppm");
    capture(guest, &inserted)?;
    check(
        &inserted,
        &[
            (pixel(4, 29), foreground, "the leading o"),
            (pixel(10, 26), background, "the top of the inserted x"),
            (pixel(10, 28), foreground, "the inserted x"),
            (pixel(15, 27), foreground, "the caret after inserting x"),
            (pixel(16, 26), foreground, "the k shifted to the third cell"),
        ],
    )?;

    guest.keys(&["backspace"])?;
    settle(guest)?;
    let deleted = disk.with_extension("desktop-notes-deleted.ppm");
    capture(guest, &deleted)?;
    check(
        &deleted,
        &[
            (pixel(9, 27), foreground, "the returned caret"),
            (
                pixel(10, 26),
                foreground,
                "the k restored to the second cell",
            ),
            (pixel(16, 26), background, "the emptied third cell"),
        ],
    )?;

    // Selection (docs/adr/gui-notes-selection.md): Shift+End selects the
    // k, Ctrl+X cuts it to the clipboard and Ctrl+V puts it back.
    guest.keys(&["shift-end"])?;
    settle(guest)?;
    let selected = disk.with_extension("desktop-notes-selected.ppm");
    capture(guest, &selected)?;
    check(
        &selected,
        &[
            (pixel(15, 33), NOTES_SELECTION, "the selected k"),
            (pixel(9, 33), background, "the unselected o"),
        ],
    )?;
    guest.keys(&["ctrl-x"])?;
    wait_for(guest, "Desktop: window 2 copied 1 bytes\r\n")?;
    guest.keys(&["ctrl-v"])?;
    wait_for(guest, "Desktop: window 2 pasted 1 bytes\r\n")?;
    settle(guest)?;
    let restored = disk.with_extension("desktop-notes-pasted.ppm");
    capture(guest, &restored)?;
    check(
        &restored,
        &[
            (pixel(10, 26), foreground, "the pasted k"),
            (pixel(15, 33), background, "no selection after the paste"),
        ],
    )?;
    println!(
        "Desktop Notes: Shift+End selected, Ctrl+X cut and Ctrl+V pasted through the clipboard."
    );

    // Change both rows using only the keyboard. The first sequence changes
    // "ok" into "xk", the second changes "hix" into "hiyx".
    guest.keys(&["home", "delete", "end", "left", "x"])?;
    guest.keys(&["up", "right", "y", "down"])?;
    settle(guest)?;
    let navigated = disk.with_extension("desktop-notes-keyboard.ppm");
    capture(guest, &navigated)?;
    check(
        &navigated,
        &[
            (pixel(10, 16), background, "the gap at the left of i"),
            (pixel(12, 16), foreground, "the i before the inserted y"),
            (
                pixel(16, 18),
                foreground,
                "the y inserted into the first row",
            ),
            (
                pixel(24, 20),
                foreground,
                "the original x shifted right on the first row",
            ),
            (
                pixel(4, 28),
                foreground,
                "the x inserted at the start of the second row",
            ),
            (pixel(10, 26), foreground, "the k retained after Delete"),
            (
                pixel(15, 27),
                foreground,
                "the caret clamped to the short row",
            ),
            (
                pixel(21, 17),
                background,
                "the caret removed from the first row",
            ),
        ],
    )
}

/// Milestone 090: the console restarts a desktop server that faults twice,
/// then returns to the prompt when it faults a third time.
fn test_restart(guest: &mut Guest) -> Result<()> {
    type_line(guest, "run desktop")?;
    for run in 0..=2 {
        // Each run opens with both clients' first frames.
        guest
            .prompt_text("Escape closes.\r\n", 3 + run)
            .map_err(|_| {
                format!(
                    "desktop run {run} did not open. See {}",
                    guest.log.display()
                )
            })?;
        for window in 1..=2 {
            wait_after(
                guest,
                "Escape closes.",
                3 + run,
                &format!("Desktop: window {window} frame 1\r\n"),
            )?;
        }
        guest.keys(&["grave_accent"])?;
        let next = if run < 2 {
            format!("\r\nDesktop faulted; restarting ({} of 2).\r\n", run + 1)
        } else {
            "\r\nDesktop faulted and could not restart.\r\n".to_owned()
        };
        wait_after(guest, "Escape closes.", 3 + run, &next)?;
    }
    let trace = guest.prompt(4)?;
    let runs = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop restart run")?
        .1;
    // Every fault retires the server and frees what it held before the
    // next run, and nothing else ends.
    let faults = runs.matches("User FAULT: task=5 vector=6").count();
    let releases = runs.matches("Display release: task=5").count();
    let cancels = runs.matches("Task cancel: ").count();
    let destroyed = runs.matches("Buffer destroy: ").count();
    if (faults, releases, cancels, destroyed) != (3, 3, 6, 6) {
        return Err(format!(
            "unexpected restart cleanup: {faults} faults, {releases} releases, {cancels} cancellations, {destroyed} buffers. See {}",
            guest.log.display()
        )
        .into());
    }
    for line in [
        "Desktop closed.",
        "Desktop finished with errors.",
        "Desktop faulted; restarting (3",
    ] {
        if runs.contains(line) {
            return Err(format!("unexpected {line:?} after the restarts").into());
        }
    }

    // A new run starts with a fresh budget, and a restarted server closes
    // normally.
    type_line(guest, "run desktop")?;
    wait_after(guest, "Starting desktop.", 3, "Escape closes.\r\n")?;
    wait_after(guest, "Escape closes.", 6, "Desktop: window 2 frame 1\r\n")?;
    guest.keys(&["grave_accent"])?;
    wait_after(
        guest,
        "Escape closes.",
        6,
        "\r\nDesktop faulted; restarting (1 of 2).\r\n",
    )?;
    wait_after(guest, "Escape closes.", 7, "Desktop: window 2 frame 1\r\n")?;
    guest.keys(&["esc"])?;
    let trace = guest.prompt(5)?;
    if !trace
        .rsplit_once("Desktop faulted; restarting (1 of 2).")
        .is_some_and(|(_, rest)| rest.contains("\r\nDesktop closed.\r\n"))
    {
        return Err(format!(
            "the restarted desktop did not close normally. See {}",
            guest.log.display()
        )
        .into());
    }
    Ok(())
}

/// Exercise window chrome with live clients and check that close collects
/// just the selected child and lets the launcher start a fresh instance.
fn test_window_controls(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 8)?;
    let layout = parse_layout(
        trace
            .rsplit_once("Starting desktop.")
            .ok_or("missing desktop run")?
            .1,
    )?;
    let (width, height) = layout.screen;
    let scale = layout.title / 12;
    let model = Desktop::new(desktop::geometry(
        width as usize,
        height as usize,
        scale as usize,
    ))
    .ok_or("invalid desktop geometry")?;
    let center = |rect: Rect| {
        (
            (rect.x + rect.width / 2) as i64,
            (rect.y + rect.height / 2) as i64,
        )
    };
    let (left, top) = layout.second;
    let right = left + layout.size.0;
    let note_ink = |x, y| (x + 5 * scale, y + layout.title + 16 * scale);
    let vacated = (right - 10 * scale, top + layout.title + 24 * scale);
    let title = (right - 2 * scale, top + scale);
    let minimize = center(model.control(1, Control::Minimize));
    let maximize = center(model.control(1, Control::Maximize));
    let close = center(model.control(1, Control::Close));
    let launcher = center(model.task_button(1));
    let mut cursor = layout.cursor;
    for window in 1..=2 {
        wait_for(guest, &format!("Desktop: window {window} frame 1\r\n"))?;
    }
    guest.keys(&["h"])?;
    wait_for(guest, "Desktop: window 2 frame 2\r\n")?;

    // Dragging away from a pressed close button cancels it.
    move_to(guest, &mut cursor, close)?;
    guest.send(b"mouse_button 1\n")?;
    move_to(guest, &mut cursor, (close.0, close.1 + layout.title))?;
    guest.send(b"mouse_button 0\n")?;
    wait_for(
        guest,
        &format!("Desktop: release at {},{}\r\n", cursor.0, cursor.1),
    )?;
    guest.keys(&["i"])?;
    wait_for(guest, "Desktop: window 2 frame 3\r\n")?;

    click_at(guest, &mut cursor, minimize)?;
    wait_for(guest, "Desktop: window 2 minimized\r\n")?;
    wait_for(guest, "Desktop: window 1 frame 2\r\n")?;
    guest.keys(&["x"])?;
    wait_for(guest, "Desktop: window 1 frame 3\r\n")?;
    let minimized = disk.with_extension("desktop-window-minimized.ppm");
    capture(guest, &minimized)?;
    check(
        &minimized,
        &[(vacated, DESK, "where the minimized notes window stood")],
    )?;

    click_at(guest, &mut cursor, launcher)?;
    wait_for(guest, "Desktop: window 2 restored\r\n")?;
    let restored = disk.with_extension("desktop-window-restored.ppm");
    capture(guest, &restored)?;
    check(
        &restored,
        &[
            (title, ACCENT, "the focused, restored title"),
            (note_ink(left, top), CLIENT_TEXT[1], "the preserved note"),
        ],
    )?;

    click_at(guest, &mut cursor, maximize)?;
    wait_for(guest, "Desktop: window 2 maximized\r\n")?;
    wait_for(
        guest,
        &format!(
            "Desktop: window 2 surface {}x{}\r\n",
            width / scale - 2,
            (height - 2 * layout.title) / scale - 1,
        ),
    )?;
    settle(guest)?;
    let maximized = disk.with_extension("desktop-window-maximized.ppm");
    capture(guest, &maximized)?;
    check(
        &maximized,
        &[
            (
                (width - 2 * scale, scale),
                ACCENT,
                "the title at the top edge",
            ),
            (
                (width - 2 * scale, height - layout.title - 8 * scale),
                CLIENT_BACKGROUNDS[1],
                "the app fills the body above the taskbar",
            ),
            (
                (width - 2 * scale, height - 2 * scale),
                CONSOLE,
                "the taskbar below the window",
            ),
            (note_ink(0, 0), CLIENT_TEXT[1], "the maximized note"),
        ],
    )?;
    click_at(
        guest,
        &mut cursor,
        (width - right + maximize.0, maximize.1 - top),
    )?;
    wait_after(
        guest,
        "Desktop: window 2 maximized",
        1,
        "Desktop: window 2 restored\r\n",
    )?;
    capture(guest, &restored)?;
    check(
        &restored,
        &[
            (title, ACCENT, "the title returned to its previous frame"),
            (
                (width - 2 * scale, scale),
                DESK,
                "the work area after returning to normal size",
            ),
        ],
    )?;

    click_at(guest, &mut cursor, close)?;
    wait_for(guest, "Desktop: window 2 closed\r\n")?;
    let trace = guest.trace()?;
    let (_, latest) = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?;
    if ![
        "Buffer release: id=4 ",
        "Task cancel: id=4",
        "Desktop client collected: id=4",
        "Buffer destroy: ",
    ]
    .into_iter()
    .all(|entry| latest.contains(entry))
        || latest.contains("Task cancel: id=3")
    {
        return Err("closing Notes did not retire just its own task and surface".into());
    }
    let closed = disk.with_extension("desktop-window-closed.ppm");
    capture(guest, &closed)?;
    check(
        &closed,
        &[(vacated, DESK, "where the closed notes window stood")],
    )?;

    click_at(guest, &mut cursor, launcher)?;
    wait_for(guest, "Desktop: window 2 opened\r\n")?;
    wait_after(
        guest,
        "Desktop: window 2 opened",
        1,
        "Desktop: window 2 frame 1\r\n",
    )?;
    wait_for(guest, "Task spawn: id=5 executable=3 ")?;
    let reopened = disk.with_extension("desktop-window-reopened.ppm");
    capture(guest, &reopened)?;
    check(
        &reopened,
        &[
            (
                note_ink(left, top),
                CLIENT_BACKGROUNDS[1],
                "the empty note in a new instance",
            ),
            (title, ACCENT, "the reopened window's title"),
        ],
    )?;

    // A client may already have faulted when its window is closed.
    click_at(guest, &mut cursor, center(model.task_button(0)))?;
    wait_for(guest, "Desktop: window 1 activated\r\n")?;
    guest.keys(&["shift-1"])?;
    wait_for(guest, "Task child: id=3 faulted")?;
    click_at(guest, &mut cursor, center(model.control(0, Control::Close)))?;
    wait_for(guest, "Desktop: window 1 closed\r\n")?;
    wait_for(guest, "Desktop client collected: id=3")?;

    guest.keys(&["esc"])?;
    guest.prompt(6)?;
    println!(
        "Desktop window controls: verified minimize, focus, maximize, restore, close and relaunch."
    );
    Ok(())
}

fn test_launcher(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 9)?;
    let layout = parse_layout(
        trace
            .rsplit_once("Starting desktop.")
            .ok_or("missing desktop run")?
            .1,
    )?;
    let scale = layout.title / 12;
    let (width, height) = layout.screen;
    let mut model = Desktop::new(desktop::geometry(
        width as usize,
        height as usize,
        scale as usize,
    ))
    .ok_or("invalid desktop geometry")?;
    model.enable_notes();
    model.enable_terminal();
    model.enable_files();
    let button = center(model.launcher_button());
    let mut cursor = layout.cursor;
    let third = model.window(2).frame;
    let pixel = |(left, top): (i64, i64), x: i64, y: i64| {
        (left + (1 + x) * scale, top + layout.title + y * scale)
    };
    let origin = (third.x as i64, third.y as i64);
    let first_sample = pixel(layout.first, 80, 20);
    let original_note = pixel(layout.second, 4, 16);
    let third_ink = pixel(origin, 4, 18);
    let gap = (
        origin.0 + third.width as i64 / 2,
        origin.1 + third.height as i64 - 4 * scale,
    );
    let task = model.task_button(2);
    let task_sample = (task.x as i64 + scale, task.y as i64 + scale);
    for window in 1..=2 {
        wait_for(guest, &format!("Desktop: window {window} frame 1\r\n"))?;
    }

    click_at(guest, &mut cursor, button)?;
    wait_for(guest, "Desktop: launcher opened\r\n")?;
    let choice = model.launcher_item(App::Notes);
    let item_sample = (choice.x as i64 + scale, choice.y as i64 + scale);
    let menu = disk.with_extension("desktop-launcher-menu.ppm");
    capture(guest, &menu)?;
    check(
        &menu,
        &[(
            item_sample,
            [0x32, 0x44, 0x58],
            "the enabled Notes menu entry",
        )],
    )?;
    guest.keys(&["esc"])?;
    wait_for(guest, "Desktop: launcher dismissed\r\n")?;
    guest.keys(&["h"])?;
    wait_for(guest, "Desktop: window 2 frame 2\r\n")?;

    click_at(guest, &mut cursor, button)?;
    guest.prompt_text("Desktop: launcher opened\r\n", 2)?;
    click_at(guest, &mut cursor, center(choice))?;
    wait_for(guest, "Desktop: window 3 opened\r\n")?;
    wait_for(guest, "Task spawn: id=5 executable=3 ")?;
    wait_for(guest, "Desktop: window 3 frame 1\r\n")?;
    let three = disk.with_extension("desktop-launcher-three.ppm");
    capture(guest, &three)?;
    check(
        &three,
        &[
            (first_sample, CLIENT_BACKGROUNDS[0], "the original demo"),
            (original_note, CLIENT_TEXT[1], "the original note"),
            (third_ink, CLIENT_BACKGROUNDS[1], "the new blank note"),
        ],
    )?;
    guest.keys(&["x"])?;
    wait_for(guest, "Desktop: window 3 frame 2\r\n")?;
    capture(guest, &three)?;
    check(
        &three,
        &[(third_ink, CLIENT_TEXT[1], "typed text in the new note")],
    )?;

    // Demo clients fill the remaining windows, each in a paged task slot
    // (docs/adr/kernel-task-pool.md).
    let demo = model.launcher_item(App::Demo);
    for window in 4..=desktop::WINDOWS {
        click_at(guest, &mut cursor, button)?;
        guest.prompt_text("Desktop: launcher opened\r\n", window - 1)?;
        click_at(guest, &mut cursor, center(demo))?;
        wait_for(guest, &format!("Desktop: window {window} opened\r\n"))?;
        wait_for(guest, &format!("Desktop: window {window} frame 1\r\n"))?;
    }
    let opened = desktop::WINDOWS - 3;

    // A full launcher stays open and starts no task.
    click_at(guest, &mut cursor, button)?;
    guest.prompt_text("Desktop: launcher opened\r\n", 3 + opened)?;
    let full = disk.with_extension("desktop-launcher-full.ppm");
    capture(guest, &full)?;
    let row_height = choice.height as i64;
    let full_item_sample = (item_sample.0, item_sample.1 - row_height);
    check(
        &full,
        &[(
            full_item_sample,
            [0x24, 0x31, 0x43],
            "the disabled app entry at capacity",
        )],
    )?;
    let mut full_demo = center(demo);
    full_demo.1 -= row_height;
    click_at(guest, &mut cursor, full_demo)?;
    wait_for(
        guest,
        &format!("Desktop: release at {},{}\r\n", cursor.0, cursor.1),
    )?;
    if guest
        .trace()?
        .rsplit_once("Starting desktop.")
        // The session's init also spawned the server.
        .is_some_and(|(_, current)| current.matches("Task spawn: ").count() != desktop::WINDOWS + 1)
    {
        return Err("the full launcher changed the client count".into());
    }
    guest.keys(&["esc"])?;
    wait_after(
        guest,
        "Desktop: launcher opened",
        3 + opened,
        "Desktop: launcher dismissed\r\n",
    )?;
    // Closing the added windows from the top returns three.
    for window in (4..=desktop::WINDOWS).rev() {
        click_at(
            guest,
            &mut cursor,
            center(model.control(window - 1, Control::Close)),
        )?;
        wait_for(guest, &format!("Desktop: window {window} closed\r\n"))?;
    }

    click_at(
        guest,
        &mut cursor,
        center(model.control(2, Control::Minimize)),
    )?;
    wait_for(guest, "Desktop: window 3 minimized\r\n")?;
    let minimized = disk.with_extension("desktop-launcher-minimized.ppm");
    capture(guest, &minimized)?;
    check(&minimized, &[(gap, DESK, "the minimized third frame")])?;
    click_at(guest, &mut cursor, center(task))?;
    wait_for(guest, "Desktop: window 3 restored\r\n")?;
    let restored = disk.with_extension("desktop-launcher-restored.ppm");
    capture(guest, &restored)?;
    check(
        &restored,
        &[
            (third_ink, CLIENT_TEXT[1], "the retained second note"),
            (
                original_note,
                CLIENT_TEXT[1],
                "the original note after restoration",
            ),
        ],
    )?;

    click_at(guest, &mut cursor, center(model.control(2, Control::Close)))?;
    wait_for(guest, "Desktop: window 3 closed\r\n")?;
    wait_for(guest, "Buffer release: id=5 ")?;
    wait_for(guest, "Desktop client collected: id=5")?;
    let closed = disk.with_extension("desktop-launcher-closed.ppm");
    capture(guest, &closed)?;
    check(
        &closed,
        &[
            (gap, DESK, "the closed third frame"),
            (task_sample, CONSOLE, "the removed third task button"),
            (
                original_note,
                CLIENT_TEXT[1],
                "the original note after closing",
            ),
        ],
    )?;

    click_at(guest, &mut cursor, button)?;
    guest.prompt_text("Desktop: launcher opened\r\n", 4 + opened)?;
    click_at(guest, &mut cursor, center(demo))?;
    let reuse = 6 + opened;
    wait_for(guest, &format!("Task spawn: id={reuse} executable=0 "))?;
    wait_after(
        guest,
        &format!("Task spawn: id={reuse} "),
        1,
        "Desktop: window 3 frame 1\r\n",
    )?;
    let reused = disk.with_extension("desktop-launcher-reused.ppm");
    capture(guest, &reused)?;
    check(
        &reused,
        &[
            (
                pixel(origin, 70, 36),
                [0x22, 0x50, 0x4c],
                "the demo in the reused window",
            ),
            (
                original_note,
                CLIENT_TEXT[1],
                "the original note after reusing the slot",
            ),
        ],
    )?;

    guest.keys(&["esc"])?;
    guest.prompt(7)?;
    println!(
        "Desktop launcher: eight clients, capacity limit and independent slot reuse verified."
    );
    Ok(())
}

fn test_responsive_notes(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 10)?;
    let (_, session) = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?;
    let layout = parse_layout(session)?;
    let scale = layout.title / 12;
    let (width, height) = layout.screen;
    let (left, top) = layout.second;
    let mut geometry = Desktop::new(desktop::geometry(
        width as usize,
        height as usize,
        scale as usize,
    ))
    .ok_or("invalid desktop geometry")?;
    geometry.enable_notes();
    geometry.enable_terminal();
    geometry.enable_files();
    let center = |rect: Rect| {
        (
            (rect.x + rect.width / 2) as i64,
            (rect.y + rect.height / 2) as i64,
        )
    };
    let pixel = |(left, top): (i64, i64), (x, y): (i64, i64)| {
        (left + (1 + x) * scale, top + layout.title + y * scale)
    };
    let origin = (left, top);
    let mut cursor = layout.cursor;
    let (mut frame_width, mut frame_height) = layout.size;
    let mut resize =
        |guest: &mut Guest, cursor: &mut (i64, i64), (w, h): (i64, i64)| -> Result<()> {
            move_to(
                guest,
                cursor,
                (left + frame_width - 2, top + frame_height - 2),
            )?;
            guest.send(b"mouse_button 1\n")?;
            move_to(guest, cursor, (left + w - 2, top + h - 2))?;
            guest.send(b"mouse_button 0\n")?;
            wait_for(guest, &format!("Desktop: window 2 resized to {w}x{h}\r\n"))?;
            wait_for(
                guest,
                &format!(
                    "Desktop: window 2 surface {}x{}\r\n",
                    w / scale - 2,
                    (h - layout.title) / scale - 1,
                ),
            )?;
            (frame_width, frame_height) = (w, h);
            Ok(())
        };

    wait_for(guest, "Desktop: window 2 frame 1\r\n")?;
    guest.keys(&["a", "b", "c", "d", "e", "f", "g", "h", "i"])?;
    settle(guest)?;
    click_at(guest, &mut cursor, center(geometry.launcher_button()))?;
    wait_for(guest, "Desktop: launcher opened\r\n")?;
    click_at(
        guest,
        &mut cursor,
        center(geometry.launcher_item(App::Notes)),
    )?;
    wait_for(guest, "Desktop: window 3 frame 1\r\n")?;
    guest.keys(&["h"])?;
    wait_for(guest, "Desktop: window 3 frame 2\r\n")?;
    let third = geometry.window(2).frame;
    let other = pixel((third.x as i64, third.y as i64), (4, 16));
    click_at(guest, &mut cursor, center(geometry.task_button(1)))?;
    wait_for(guest, "Desktop: window 2 activated\r\n")?;

    resize(guest, &mut cursor, (32 * scale, 79 * scale))?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let narrow = disk.with_extension("desktop-notes-reflow-narrow.ppm");
    capture(guest, &narrow)?;
    check(
        &narrow,
        &[
            (
                pixel(origin, (9, 37)),
                CLIENT_TEXT[1],
                "the caret on the third visual row",
            ),
            (
                pixel(origin, (4, 30)),
                CLIENT_TEXT[1],
                "wrapped text on the second visual row",
            ),
            (
                other,
                CLIENT_TEXT[1],
                "the second instance in its original frame",
            ),
        ],
    )?;

    click_at(guest, &mut cursor, pixel(origin, (10, 27)))?;
    wait_for(
        guest,
        "Desktop: window 2 surface release at 10,27 after 0 moves\r\n",
    )?;
    guest.keys(&["x"])?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let edited = disk.with_extension("desktop-notes-reflow-edited.ppm");
    capture(guest, &edited)?;
    check(
        &edited,
        &[
            (
                pixel(origin, (10, 28)),
                CLIENT_TEXT[1],
                "the insertion on a wrapped row",
            ),
            (
                pixel(origin, (15, 27)),
                CLIENT_TEXT[1],
                "the caret after the insertion",
            ),
        ],
    )?;

    resize(guest, &mut cursor, layout.size)?;
    let maximize = center(geometry.control(1, Control::Maximize));
    click_at(guest, &mut cursor, maximize)?;
    wait_for(guest, "Desktop: window 2 maximized\r\n")?;
    wait_for(
        guest,
        &format!(
            "Desktop: window 2 surface {}x{}\r\n",
            width / scale - 2,
            (height - 2 * layout.title) / scale - 1,
        ),
    )?;
    settle(guest)?;
    let large = disk.with_extension("desktop-notes-reflow-maximized.ppm");
    capture(guest, &large)?;
    check(
        &large,
        &[
            (
                pixel((0, 0), (39, 17)),
                CLIENT_TEXT[1],
                "the caret at its original text offset",
            ),
            (
                pixel((0, 0), (500, 220)),
                CLIENT_BACKGROUNDS[1],
                "Notes at the far end of its new surface",
            ),
        ],
    )?;
    click_at(guest, &mut cursor, pixel((0, 0), (160, 27)))?;
    wait_for(
        guest,
        "Desktop: window 2 surface release at 160,27 after 0 moves\r\n",
    )?;
    guest.keys(&["h"])?;
    let restore = (width - left - layout.size.0 + maximize.0, maximize.1 - top);
    click_at(guest, &mut cursor, restore)?;
    wait_for(guest, "Desktop: window 2 restored\r\n")?;
    settle(guest)?;
    let restored = disk.with_extension("desktop-notes-reflow-restored.ppm");
    capture(guest, &restored)?;
    check(
        &restored,
        &[
            (
                pixel(origin, (34, 18)),
                CLIENT_TEXT[1],
                "the insertion preserved in the wider first line",
            ),
            (
                pixel(origin, (4, 26)),
                CLIENT_TEXT[1],
                "text entered after clicking beyond the old surface",
            ),
            (
                other,
                CLIENT_TEXT[1],
                "the independent second instance after restoring",
            ),
        ],
    )?;
    guest.keys(&["esc"])?;
    guest.prompt(8)?;
    println!(
        "Desktop Notes resize: viewport reflow, caret, focus and pointer coordinates verified."
    );
    Ok(())
}

fn window_data_disk(path: &Path) -> Result<()> {
    vfs_disk::create(path, vfs_disk::Format::Raw)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut volume = Volume::open(storage::DiskFile(file))
        .map_err(|error| format!("open terminal fixture: {error:?}"))?;
    let id = volume
        .create(0, "readme.txt", Kind::File)
        .map_err(|error| format!("create terminal fixture: {error:?}"))?;
    volume
        .write_at(id, 0, b"mounted file\nsecond row\n")
        .map_err(|error| format!("write terminal fixture: {error:?}"))?;
    Ok(())
}

fn test_terminal(guest: &mut Guest, disk: &Path) -> Result<()> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 11)?;
    let (_, session) = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?;
    let layout = parse_layout(session)?;
    let scale = layout.title / 12;
    let (width, height) = layout.screen;
    let mut model = Desktop::new(desktop::geometry(
        width as usize,
        height as usize,
        scale as usize,
    ))
    .ok_or("invalid desktop geometry")?;
    model.enable_notes();
    model.enable_terminal();
    model.enable_files();
    let center = |rect: Rect| {
        (
            (rect.x + rect.width / 2) as i64,
            (rect.y + rect.height / 2) as i64,
        )
    };
    let mut cursor = layout.cursor;
    let slot = model.window(2).frame;
    let origin = (slot.x as i64 + scale, slot.y as i64 + layout.title);
    wait_for(guest, "Desktop: window 2 frame 1\r\n")?;
    click_at(guest, &mut cursor, center(model.launcher_button()))?;
    wait_for(guest, "Desktop: launcher opened\r\n")?;
    click_at(
        guest,
        &mut cursor,
        center(model.launcher_item(App::Terminal)),
    )?;
    wait_for(guest, "Desktop: window 3 opened\r\n")?;
    wait_for(guest, "Task spawn: id=5 executable=0 ")?;
    wait_for(guest, "Desktop: window 3 frame 1\r\n")?;
    guest.keys(&["e", "c", "h", "o", "spc", "a", "b", "d"])?;
    let after_a = 4 + b"nova> echo a".len() as i64 * CELL_WIDTH as i64;
    click_at(
        guest,
        &mut cursor,
        (origin.0 + after_a * scale, origin.1 + 16 * scale),
    )?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let caret = disk.with_extension("desktop-widgets-terminal-caret.ppm");
    capture(guest, &caret)?;
    check(
        &caret,
        &[(
            (origin.0 + after_a * scale, origin.1 + 20 * scale),
            ACCENT,
            "the terminal caret after the clicked character",
        )],
    )?;
    guest.keys(&["right", "c", "ret"])?;
    settle(guest)?;
    let edited = disk.with_extension("desktop-terminal-edit.ppm");
    capture(guest, &edited)?;
    check_terminal_row(&edited, origin, scale, 1, b"nova> echo abcd")?;
    check_terminal_row(&edited, origin, scale, 2, b"abcd")?;

    for command in ["clear", "cd /data", "pwd", "ls", "cat readme.txt"] {
        type_line(guest, command)?;
    }
    settle(guest)?;
    let files = disk.with_extension("desktop-terminal-files.ppm");
    capture(guest, &files)?;
    check_terminal_row(&files, origin, scale, 2, b"/data")?;
    check_terminal_row(&files, origin, scale, 4, b"system")?;
    check_terminal_row(&files, origin, scale, 5, b"readme.txt")?;
    check_terminal_row(&files, origin, scale, 7, b"mounted file")?;
    check_terminal_row(&files, origin, scale, 8, b"second row")?;

    let right = slot.x as i64 + slot.width as i64 - 2;
    let grip = |height| (right, slot.y as i64 + height - 2);
    let resize = |guest: &mut Guest, cursor: &mut (i64, i64), from, to| -> Result<()> {
        move_to(guest, cursor, grip(from))?;
        guest.send(b"mouse_button 1\n")?;
        move_to(guest, cursor, grip(to))?;
        guest.send(b"mouse_button 0\n")?;
        wait_for(
            guest,
            &format!("Desktop: window 3 resized to {}x{to}\r\n", slot.width),
        )?;
        wait_for(
            guest,
            &format!(
                "Desktop: window 3 surface {}x{}\r\n",
                slot.width as i64 / scale - 2,
                (to - layout.title) / scale - 1,
            ),
        )?;
        Ok(())
    };
    let short = 60 * scale;
    resize(guest, &mut cursor, slot.height as i64, short)?;
    // Page Up scrolls back by all visible rows but one.
    guest.keys(&["pgup"])?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let scrolled = disk.with_extension("desktop-terminal-scrollback.ppm");
    capture(guest, &scrolled)?;
    check_terminal_row(&scrolled, origin, scale, 0, b"system")?;
    resize(guest, &mut cursor, short, slot.height as i64)?;

    click_at(
        guest,
        &mut cursor,
        center(model.control(2, Control::Minimize)),
    )?;
    wait_for(guest, "Desktop: window 3 minimized\r\n")?;
    guest.keys(&["h"])?;
    click_at(guest, &mut cursor, center(model.task_button(2)))?;
    wait_for(guest, "Desktop: window 3 restored\r\n")?;
    settle(guest)?;
    let restored = disk.with_extension("desktop-terminal-restored.ppm");
    capture(guest, &restored)?;
    check_terminal_row(&restored, origin, scale, 7, b"mounted file")?;
    let note = layout.second;
    check(
        &restored,
        &[(
            (note.0 + 5 * scale, note.1 + layout.title + 16 * scale),
            CLIENT_TEXT[1],
            "the key sent to Notes while Terminal was minimized",
        )],
    )?;
    verify_terminal_programs(guest, disk, origin, scale, &mut cursor)?;
    verify_terminal_clipboard(guest, disk, origin, scale, &mut cursor)?;

    // Closing the Terminal cancels the program it runs.
    type_line(guest, "notes")?;
    wait_for(guest, "Task spawn: id=11 executable=3 ")?;
    click_at(guest, &mut cursor, center(model.control(2, Control::Close)))?;
    wait_for(guest, "Desktop: window 3 closed\r\n")?;
    wait_for(guest, "Task cancel: id=11\n")?;
    wait_for(guest, "Desktop client collected: id=5")?;

    // A new Terminal loads the saved history: Up recalls the last command
    // of the closed one (docs/adr/gui-terminal-history.md).
    const LOAD: &str = "Terminal history: load ";
    let loads = guest.trace()?.matches(LOAD).count();
    click_at(guest, &mut cursor, center(model.launcher_button()))?;
    wait_for(guest, "Desktop: launcher opened\r\n")?;
    click_at(
        guest,
        &mut cursor,
        center(model.launcher_item(App::Terminal)),
    )?;
    wait_after(guest, LOAD, loads + 1, "\n")?;
    let trace = guest.trace()?;
    let (_, loaded) = trace
        .rsplit_once(LOAD)
        .ok_or("the history load is missing")?;
    if loaded.starts_with("0 bytes") || loaded.starts_with("failed") {
        return Err(format!(
            "the reopened Terminal found no history: {}",
            loaded.lines().next().unwrap_or("")
        )
        .into());
    }
    wait_after(guest, LOAD, loads + 1, "Desktop: window 3 frame ")?;
    guest.keys(&["up"])?;
    move_to(guest, &mut cursor, (20, 20))?;
    settle(guest)?;
    let recalled = disk.with_extension("desktop-terminal-history.ppm");
    capture(guest, &recalled)?;
    check_terminal_row(&recalled, origin, scale, 0, b"Type help for commands.")?;
    // The prompt has its own colour; the recalled command follows it.
    check_gui_text(
        &recalled,
        (
            origin.0 + (4 + 6 * CELL_WIDTH as i64) * scale,
            origin.1 + (4 + 9) * scale,
        ),
        scale,
        b"notes",
        BODY,
        CONSOLE,
    )?;
    guest.keys(&["ctrl-u"])?;
    click_at(guest, &mut cursor, center(model.control(2, Control::Close)))?;
    wait_after(guest, LOAD, loads + 1, "Desktop client collected: ")?;
    println!("Desktop Terminal: a reopened Terminal recalled the last command of the closed one.");
    guest.keys(&["esc"])?;
    guest.prompt(9)?;
    println!(
        "Desktop Terminal: pointer and keyboard editing, mounted VFS output and window lifetime verified."
    );
    println!(
        "Desktop Terminal: programs run as its children with captured output, a full buffer holds the writer, and closing the window cancels the program."
    );
    Ok(())
}

/// Run programs in the Terminal (docs/adr/kernel-session-parents.md): their
/// console output reaches its window and not the serial console, a program
/// that writes more than the buffer holds waits for the Terminal. The probe
/// image's hello also checks that it cannot spawn or make a parent's calls.
/// Escape closes this probe desktop, so the session scenario stops a program
/// with it.
fn verify_terminal_programs(
    guest: &mut Guest,
    disk: &Path,
    origin: (i64, i64),
    scale: i64,
    cursor: &mut (i64, i64),
) -> Result<()> {
    type_line(guest, "clear")?;
    type_line(guest, "hello")?;
    wait_for(guest, "Task spawn: id=6 executable=1 ")?;
    wait_for(guest, "Task child: id=6 exited\n")?;
    wait_for(guest, "Task output: id=6 bytes=37 waits=0 input=0\n")?;
    settle(guest)?;
    let ran = disk.with_extension("desktop-terminal-program.ppm");
    capture(guest, &ran)?;
    check_terminal_row(&ran, origin, scale, 0, b"nova> hello")?;
    check_terminal_row(&ran, origin, scale, 1, b"Hello from a RAM")?;

    type_line(guest, "hello flood")?;
    wait_for(guest, "Task spawn: id=7 executable=1 ")?;
    let marker = "Task output: id=7 bytes=7100 waits=";
    wait_for(guest, marker)?;
    let trace = guest.trace()?;
    let waits = trace
        .rsplit_once(marker)
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|count| count.parse::<u64>().ok())
        .ok_or("the flood's output waits are missing")?;
    if waits == 0 {
        return Err("the flood never waited for the Terminal to read its output".into());
    }
    let since = trace
        .rsplit_once("Task spawn: id=6 ")
        .map_or("", |(_, rest)| rest);
    if since.contains("Hello from a RAM") || since.contains("Line 099: ") {
        return Err("a Terminal program's output reached the serial console".into());
    }
    verify_terminal_wheel(guest, disk, origin, scale, cursor)?;

    // Typed lines go to the running program's standard input
    // (docs/adr/kernel-terminal-input.md).
    type_line(guest, "clear")?;
    type_line(guest, "hello read")?;
    wait_for(guest, "Task spawn: id=8 executable=1 ")?;
    type_line(guest, "abc")?;
    type_line(guest, "quit")?;
    wait_for(guest, "Task output: id=8 bytes=13 waits=0 input=9\n")?;
    settle(guest)?;
    let read = disk.with_extension("desktop-terminal-input.ppm");
    capture(guest, &read)?;
    for (row, text) in [
        b"nova> hello read".as_slice(),
        b"abc",
        b"got: abc",
        b"quit",
        b"bye",
    ]
    .into_iter()
    .enumerate()
    {
        check_terminal_row(&read, origin, scale, row as i64, text)?;
    }

    // Terminal keys (docs/adr/gui-terminal-keys.md): Tab completes a
    // command, Up recalls it, Ctrl+C drops a line and Ctrl+D ends a
    // program's input after the typed text.
    type_line(guest, "clear")?;
    guest.keys(&["e", "c", "tab", "h", "i", "ret"])?;
    guest.keys(&["up", "ret"])?;
    guest.keys(&["x", "y", "z", "ctrl-c"])?;
    type_line(guest, "hello read")?;
    wait_for(guest, "Task spawn: id=9 executable=1 ")?;
    guest.keys(&["a", "b", "ctrl-d"])?;
    wait_for(guest, "Task output: id=9 bytes=13 waits=0 input=2\n")?;
    guest.keys(&["l", "s"])?;
    settle(guest)?;
    let keys = disk.with_extension("desktop-terminal-keys.ppm");
    capture(guest, &keys)?;
    for (row, text) in [
        b"nova> echo hi".as_slice(),
        b"hi",
        b"nova> echo hi",
        b"hi",
        b"nova> xyz^C",
        b"nova> hello read",
        b"abend of input",
    ]
    .into_iter()
    .enumerate()
    {
        check_terminal_row(&keys, origin, scale, row as i64, text)?;
    }
    // The block cursor follows the typed text in the prompt's colour.
    check(
        &keys,
        &[(
            (
                origin.0 + (4 + 8 * 6) * scale,
                origin.1 + (4 + 7 * 9 + 7) * scale,
            ),
            ACCENT,
            "the block cursor after the typed command",
        )],
    )?;
    // Ctrl+U deletes the typed command, and Ctrl+L clears the window.
    guest.keys(&["ctrl-u", "ctrl-l"])?;

    // Alt+Shift switches to Russian (docs/adr/gui-cyrillic.md): typed
    // letters show in the Terminal and reach a program as UTF-8.
    guest.keys(&["e", "c", "h", "o", "spc", "alt-shift"])?;
    wait_for(guest, "Desktop: layout RU\r\n")?;
    guest.keys(&["g", "h", "b", "d", "t", "n", "alt-shift"])?;
    wait_for(guest, "Desktop: layout EN\r\n")?;
    guest.keys(&["ret"])?;
    type_line(guest, "hello read")?;
    wait_for(guest, "Task spawn: id=10 executable=1 ")?;
    guest.keys(&["alt-shift"])?;
    wait_for(guest, "Desktop: layout RU\r\n")?;
    guest.keys(&["v", "b", "h", "ret", "alt-shift"])?;
    wait_for(guest, "Desktop: layout EN\r\n")?;
    type_line(guest, "quit")?;
    wait_for(guest, "Task output: id=10 bytes=16 waits=0 input=12\n")?;
    settle(guest)?;
    let russian = disk.with_extension("desktop-terminal-russian.ppm");
    capture(guest, &russian)?;
    let cells = |text: &str| {
        let mut cells = Vec::new();
        nova_abi::text::decode_all(text.as_bytes(), |cell| cells.push(cell));
        cells
    };
    for (row, text) in [
        "nova> echo привет",
        "привет",
        "nova> hello read",
        "мир",
        "got: мир",
        "quit",
        "bye",
    ]
    .into_iter()
    .enumerate()
    {
        check_terminal_row(&russian, origin, scale, row as i64, &cells(text))?;
    }
    guest.keys(&["ctrl-l"])?;

    println!(
        "Desktop Terminal: hello printed 37 bytes, the flood 7100 bytes with {waits} waits, and a program read two typed lines."
    );
    println!(
        "Desktop Terminal: Tab completion, history, Ctrl+C, Ctrl+D and the block cursor verified."
    );
    println!(
        "Desktop Terminal: Alt+Shift typed Russian, shown in the window and passed to a program as UTF-8."
    );
    Ok(())
}

/// Select Terminal output with the pointer, copy it with Ctrl+C and paste
/// it with Shift+Insert (docs/adr/gui-clipboard.md).
/// Turn the wheel over the Terminal after the flood: one notch away from
/// the user shows three older rows, one toward the user returns
/// (docs/adr/gui-undo-wheel.md).
fn verify_terminal_wheel(
    guest: &mut Guest,
    disk: &Path,
    origin: (i64, i64),
    scale: i64,
    cursor: &mut (i64, i64),
) -> Result<()> {
    // Clear of the compared columns, so the cursor is not in them.
    move_to(
        guest,
        cursor,
        (origin.0 + 190 * scale, origin.1 + 50 * scale),
    )?;
    settle(guest)?;
    let bottom = disk.with_extension("desktop-terminal-wheel-bottom.ppm");
    capture(guest, &bottom)?;
    // QEMU's positive dz is a turn away from the user, which scrolls up.
    guest.send(
        b"mouse_move 0 0 1
",
    )?;
    wait_for(guest, "Desktop: window 3 wheel -1 at ")?;
    settle(guest)?;
    let back = disk.with_extension("desktop-terminal-wheel-back.ppm");
    capture(guest, &back)?;
    guest.send(
        b"mouse_move 0 0 -1
",
    )?;
    wait_for(guest, "Desktop: window 3 wheel 1 at ")?;
    settle(guest)?;
    let returned = disk.with_extension("desktop-terminal-wheel-returned.ppm");
    capture(guest, &returned)?;
    let rows = |row: i64, count: i64| {
        let top = origin.1 + (4 + row * 9) * scale;
        (
            origin.0 + 4 * scale,
            top,
            origin.0 + (4 + 30 * CELL_WIDTH as i64) * scale,
            top + count * 9 * scale,
        )
    };
    same_pixels(
        &bottom,
        rows(0, 5),
        &back,
        rows(3, 5),
        "rows scrolled back by the wheel",
    )?;
    same_pixels(
        &bottom,
        rows(0, 8),
        &returned,
        rows(0, 8),
        "rows after the wheel returned",
    )?;
    if same_pixels(&bottom, rows(0, 8), &back, rows(0, 8), "").is_ok() {
        return Err("the wheel did not scroll the Terminal".into());
    }
    move_to(guest, cursor, (20, 20))?;
    println!("Desktop Terminal: the wheel scrolled the output three rows back and returned.");
    Ok(())
}

/// Require a region of one capture to equal a region of the same size in
/// another.
fn same_pixels(
    first: &Path,
    (left, top, right, bottom): (i64, i64, i64, i64),
    second: &Path,
    (other_left, other_top, ..): (i64, i64, i64, i64),
    what: &str,
) -> Result<()> {
    let (width, _, pixels) = release::read_screen(first)?;
    let (other_width, _, other_pixels) = release::read_screen(second)?;
    for y in 0..bottom - top {
        for x in 0..right - left {
            let pixel =
                release::screen_pixel(width, &pixels, (left + x) as usize, (top + y) as usize);
            let other = release::screen_pixel(
                other_width,
                &other_pixels,
                (other_left + x) as usize,
                (other_top + y) as usize,
            );
            if pixel != other {
                return Err(format!(
                    "{what}: {},{} in {} is {pixel:02x?}, {},{} in {} is {other:02x?}",
                    left + x,
                    top + y,
                    first.display(),
                    other_left + x,
                    other_top + y,
                    second.display()
                )
                .into());
            }
        }
    }
    Ok(())
}

fn verify_terminal_clipboard(
    guest: &mut Guest,
    disk: &Path,
    origin: (i64, i64),
    scale: i64,
    cursor: &mut (i64, i64),
) -> Result<()> {
    let cell = |column: i64, row: i64| {
        (
            origin.0 + (4 + column * CELL_WIDTH as i64 + 1) * scale,
            origin.1 + (4 + row * 9 + 4) * scale,
        )
    };
    type_line(guest, "echo clip me")?;
    settle(guest)?;
    move_to(guest, cursor, cell(0, 1))?;
    guest.send(b"mouse_button 1\n")?;
    move_to(guest, cursor, cell(7, 1))?;
    guest.send(b"mouse_button 0\n")?;
    move_to(guest, cursor, (20, 20))?;
    settle(guest)?;
    let selected = disk.with_extension("desktop-terminal-selection.ppm");
    capture(guest, &selected)?;
    check(
        &selected,
        &[
            (
                (
                    origin.0 + (4 + 3 * CELL_WIDTH as i64) * scale,
                    origin.1 + (4 + 9 - 1) * scale,
                ),
                SELECTION,
                "the selected Terminal output",
            ),
            (
                (
                    origin.0 + (4 + 3 * CELL_WIDTH as i64) * scale,
                    origin.1 + (4 - 1) * scale,
                ),
                CONSOLE,
                "the unselected command row",
            ),
        ],
    )?;
    // Ctrl+C with a selection copies instead of interrupting.
    guest.keys(&["ctrl-c"])?;
    wait_for(guest, "Desktop: window 3 copied 7 bytes\r\n")?;
    guest.keys(&["e", "c", "h", "o", "spc", "shift-insert"])?;
    wait_for(guest, "Desktop: window 3 pasted 7 bytes\r\n")?;
    guest.keys(&["ret"])?;
    settle(guest)?;
    let pasted = disk.with_extension("desktop-terminal-paste.ppm");
    capture(guest, &pasted)?;
    for (row, text) in [
        b"nova> echo clip me".as_slice(),
        b"clip me",
        b"nova> echo clip me",
        b"clip me",
    ]
    .into_iter()
    .enumerate()
    {
        check_terminal_row(&pasted, origin, scale, row as i64, text)?;
    }
    guest.keys(&["ctrl-l"])?;
    println!(
        "Desktop Terminal: a pointer selection copied 7 bytes with Ctrl+C and Shift+Insert pasted them."
    );
    Ok(())
}

fn check_terminal_row(
    path: &Path,
    (left, top): (i64, i64),
    scale: i64,
    row: i64,
    expected: &[u8],
) -> Result<()> {
    check_gui_text(
        path,
        (left + 4 * scale, top + (4 + row * 9) * scale),
        scale,
        expected,
        BODY,
        CONSOLE,
    )
}

fn check_gui_text(
    path: &Path,
    start: (i64, i64),
    scale: i64,
    expected: &[u8],
    ink: [u8; 3],
    background: [u8; 3],
) -> Result<()> {
    let (width, _, pixels) = release::read_screen(path)?;
    for (index, &byte) in expected.iter().enumerate() {
        for (y, mask) in glyph(byte).into_iter().enumerate() {
            for x in 0..5 {
                let point = (
                    start.0 + (index as i64 * 6 + x) * scale,
                    start.1 + y as i64 * scale,
                );
                let lit = mask & (1 << (4 - x)) != 0;
                let expected_pixel = if lit { ink } else { background };
                if release::screen_pixel(width, &pixels, point.0 as usize, point.1 as usize)
                    != expected_pixel
                {
                    return Err(format!(
                        "expected {:?} at {},{}. See {}",
                        String::from_utf8_lossy(expected),
                        point.0,
                        point.1,
                        path.display()
                    )
                    .into());
                }
            }
        }
    }
    Ok(())
}

const FILE_SELECTION: [u8; 3] = [0x35, 0x61, 0x69];
const FILE_PANEL: [u8; 3] = [0x20, 0x30, 0x40];
const FILE_BUTTON: [u8; 3] = [0x32, 0x44, 0x58];
const FILE_BUTTON_HOVER: [u8; 3] = [0x50, 0x69, 0x7f];
const FILE_BUTTON_PRESSED: [u8; 3] = [0x22, 0x5b, 0x58];

struct FilesScene {
    layout: file_browser::Layout,
    origin: (i64, i64),
    scale: i64,
    cursor: (i64, i64),
}

impl FilesScene {
    fn point(&self, x: usize, y: usize) -> (i64, i64) {
        (
            self.origin.0 + x as i64 * self.scale,
            self.origin.1 + y as i64 * self.scale,
        )
    }

    fn click(&mut self, guest: &mut Guest, rect: Rect) -> Result<()> {
        let center = self.point(rect.x + rect.width / 2, rect.y + rect.height / 2);
        click_at(guest, &mut self.cursor, center)?;
        settle(guest)
    }

    fn aim(&mut self, guest: &mut Guest, rect: Rect) -> Result<()> {
        let center = self.point(rect.x + rect.width / 2, rect.y + rect.height / 2);
        move_to(guest, &mut self.cursor, center)
    }

    fn action(&mut self, guest: &mut Guest, action: Action) -> Result<()> {
        self.click(guest, self.layout.button(action))
    }

    fn row(&mut self, guest: &mut Guest, row: usize) -> Result<()> {
        let list = self.layout.list;
        self.click(
            guest,
            Rect::new(list.x, list.y + row * ROW_HEIGHT, list.width, ROW_HEIGHT),
        )
    }

    fn text(
        &self,
        image: &Path,
        (x, y): (usize, usize),
        bytes: &[u8],
        ink: [u8; 3],
        behind: [u8; 3],
    ) -> Result<()> {
        check_gui_text(image, self.point(x, y), self.scale, bytes, ink, behind)
    }

    fn path(&self, image: &Path, path: &[u8]) -> Result<()> {
        self.text(image, (PADDING, 4), path, ACCENT, CONSOLE)
    }

    fn check_row(&self, image: &Path, row: usize, label: &[u8], background: [u8; 3]) -> Result<()> {
        self.text(
            image,
            (
                self.layout.list.x,
                self.layout.list.y + row * ROW_HEIGHT + 2,
            ),
            label,
            BODY,
            background,
        )
    }

    /// Check the editor's first rows of text.
    fn check_editor_rows(&self, image: &Path, rows: &[&[u8]]) -> Result<()> {
        let area = self.layout.list;
        for (row, text) in rows.iter().enumerate() {
            self.text(
                image,
                (area.x + 1, area.y + row * ROW_HEIGHT + 2),
                text,
                BODY,
                FILE_PANEL,
            )?;
        }
        Ok(())
    }

    fn footer(&self, image: &Path, status: &[u8]) -> Result<()> {
        self.text(
            image,
            (self.layout.footer.x + 2, self.layout.footer.y + 2),
            status,
            BODY,
            FILE_PANEL,
        )
    }
}

fn open_files(guest: &mut Guest) -> Result<FilesScene> {
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 1)?;
    let (_, current) = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?;
    let layout = parse_layout(current)?;
    open_files_window(guest, &layout, layout.cursor, 1)
}

fn open_files_window(
    guest: &mut Guest,
    layout: &Layout,
    mut cursor: (i64, i64),
    run: usize,
) -> Result<FilesScene> {
    let scale = layout.title / 12;
    let mut model = Desktop::new(desktop::geometry(
        layout.screen.0 as usize,
        layout.screen.1 as usize,
        scale as usize,
    ))
    .ok_or("invalid desktop geometry")?;
    model.enable_notes();
    model.enable_terminal();
    model.enable_files();
    wait_after(
        guest,
        "Escape closes.",
        run,
        "Desktop: window 2 frame 1\r\n",
    )?;
    click_at(guest, &mut cursor, center(model.launcher_button()))?;
    wait_after(guest, "Escape closes.", run, "Desktop: launcher opened\r\n")?;
    click_at(guest, &mut cursor, center(model.launcher_item(App::Files)))?;
    for marker in [
        "Desktop: window 3 opened\r\n",
        // Ids keep growing across the session's restarts.
        " executable=0 reused=",
        "Files: package store writes and cross-directory rename denied.\r\n",
        "Files: heap buffer across a page read; code, guard and kernel buffers refused.\r\n",
        "Files: 48 KiB of stack in use.\r\n",
        "Files: 16384 bytes written and read in one call each; a longer read refused.\r\n",
        "Desktop: window 3 frame 1\r\n",
    ] {
        wait_after(guest, "Escape closes.", run, marker)?;
    }
    let frame = model.window(2).frame;
    let extent = desktop::body_extent(&model, 2, scale as usize).ok_or("missing file view")?;
    Ok(FilesScene {
        layout: file_browser::Layout::new(extent),
        origin: (frame.x as i64 + scale, frame.y as i64 + layout.title),
        scale,
        cursor,
    })
}

pub fn test_files(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-files-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    window_data_disk(&backing)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-files", true)?;
    guest.prompt(1)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(90);
    exercise_files(&mut guest, disk)?;
    type_line(&mut guest, "halt")?;
    guest.exit(59)?;
    test_files_reboot(disk, &backing)
}

fn exercise_files(guest: &mut Guest, disk: &Path) -> Result<()> {
    let mut scene = open_files(guest)?;
    exercise_file_widgets(guest, disk, &mut scene)?;
    scene.action(guest, Action::NewFolder)?;
    type_line(guest, "work")?;
    settle(guest)?;
    let created = disk.with_extension("desktop-files-created.ppm");
    capture(guest, &created)?;
    scene.path(&created, b"/data")?;
    scene.check_row(&created, 2, b"work", FILE_SELECTION)?;
    scene.footer(&created, b"Folder created")?;

    guest.keys(&["ret"])?;
    settle(guest)?;
    scene.action(guest, Action::NewFile)?;
    guest.keys(&["n", "e", "w", "dot", "t", "x", "t"])?;
    scene.click(guest, scene.layout.save)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let folder = disk.with_extension("desktop-files-folder.ppm");
    capture(guest, &folder)?;
    scene.path(&folder, b"/data/work")?;
    scene.check_row(&folder, 0, b"new.txt", FILE_SELECTION)?;
    scene.footer(&folder, b"File created")?;
    exercise_text_editor(guest, disk, &mut scene)?;
    exercise_delete(guest, disk, &mut scene)?;

    scene.action(guest, Action::Up)?;
    scene.row(guest, 0)?;
    scene.action(guest, Action::Rename)?;
    let field = scene.layout.field;
    let before_extension = field.x + 2 + b"readme".len() * CELL_WIDTH;
    let insertion = scene.point(before_extension, field.y + 5);
    click_at(guest, &mut scene.cursor, insertion)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let caret = disk.with_extension("desktop-widgets-caret.ppm");
    capture(guest, &caret)?;
    check(
        &caret,
        &[(
            scene.point(before_extension, field.y + 10),
            ACCENT,
            "the filename caret before the extension",
        )],
    )?;
    guest.keys(&["backspace"; 6])?;
    guest.keys(&["g", "u", "i", "d", "e", "ret"])?;
    settle(guest)?;
    let renamed = disk.with_extension("desktop-files-renamed.ppm");
    capture(guest, &renamed)?;
    scene.check_row(&renamed, 0, b"guide.txt", FILE_SELECTION)?;
    scene.footer(&renamed, b"Renamed")?;

    scene.action(guest, Action::Open)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    let preview = disk.with_extension("desktop-files-preview.ppm");
    capture(guest, &preview)?;
    scene.path(&preview, b"/data/guide.txt")?;
    scene.check_row(&preview, 0, b"mounted file", CONSOLE)?;

    scene.click(guest, scene.layout.back)?;
    scene.action(guest, Action::NewFile)?;
    type_line(guest, "guide.txt")?;
    settle(guest)?;
    let collision = disk.with_extension("desktop-files-collision.ppm");
    capture(guest, &collision)?;
    scene.footer(&collision, b"Name already exists")?;
    scene.click(guest, scene.layout.cancel)?;

    scene.action(guest, Action::Up)?;
    scene.row(guest, 0)?;
    scene.action(guest, Action::Open)?;
    scene.action(guest, Action::NewFile)?;
    let boot = disk.with_extension("desktop-files-boot.ppm");
    capture(guest, &boot)?;
    scene.path(&boot, b"/boot")?;
    scene.check_row(&boot, 0, b"desktop.elf", CONSOLE)?;
    let create = scene.layout.button(Action::NewFile);
    check(
        &boot,
        &[(
            scene.point(create.x + 1, create.y + 1),
            FILE_PANEL,
            "the disabled create action on /boot",
        )],
    )?;

    guest.keys(&["esc"])?;
    guest.prompt(2)?;
    Ok(())
}

/// In /data/work, delete a new file with the Delete button and then the
/// Delete key, and leave a non-empty folder that the VFS refuses to remove.
/// The reboot phase checks the volume.
fn exercise_delete(guest: &mut Guest, disk: &Path, scene: &mut FilesScene) -> Result<()> {
    scene.action(guest, Action::NewFile)?;
    type_line(guest, "old.txt")?;
    settle(guest)?;
    scene.action(guest, Action::Delete)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let armed = disk.with_extension("desktop-files-delete-armed.ppm");
    capture(guest, &armed)?;
    scene.check_row(&armed, 1, b"old.txt", FILE_SELECTION)?;
    scene.footer(&armed, b"Press Delete again to remove it")?;
    guest.keys(&["delete"])?;
    settle(guest)?;
    let deleted = disk.with_extension("desktop-files-deleted.ppm");
    capture(guest, &deleted)?;
    scene.check_row(&deleted, 0, b"new.txt", FILE_SELECTION)?;
    scene.check_row(&deleted, 1, b"       ", CONSOLE)?;
    scene.footer(&deleted, b"Deleted")?;

    scene.action(guest, Action::NewFolder)?;
    type_line(guest, "keep")?;
    settle(guest)?;
    guest.keys(&["ret"])?;
    settle(guest)?;
    scene.action(guest, Action::NewFile)?;
    type_line(guest, "inner.txt")?;
    settle(guest)?;
    scene.action(guest, Action::Up)?;
    // keep sorts before new.txt.
    scene.row(guest, 0)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    guest.keys(&["delete", "delete"])?;
    settle(guest)?;
    let refused = disk.with_extension("desktop-files-delete-refused.ppm");
    capture(guest, &refused)?;
    scene.check_row(&refused, 0, b"keep", FILE_SELECTION)?;
    scene.footer(&refused, b"Folder is not empty")?;
    println!("Desktop Files: confirmed delete by button and key, non-empty folder refused.");
    Ok(())
}

/// Open the new empty file, edit two lines, save them and return to the
/// folder. The reboot phase reads the saved bytes from the volume.
fn exercise_text_editor(guest: &mut Guest, disk: &Path, scene: &mut FilesScene) -> Result<()> {
    scene.action(guest, Action::Open)?;
    scene.click(guest, scene.layout.edit)?;
    guest.keys(&["h", "e", "l", "l", "o", "ret", "w", "o", "r", "l", "d"])?;
    guest.keys(&["home"])?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let edited = disk.with_extension("desktop-editor-typed.ppm");
    capture(guest, &edited)?;
    scene.path(&edited, b"/data/work/new.txt")?;
    let area = scene.layout.list;
    for (row, text) in [b"hello".as_slice(), b"world"].into_iter().enumerate() {
        scene.text(
            &edited,
            (area.x + 1, area.y + row * ROW_HEIGHT + 2),
            text,
            BODY,
            FILE_PANEL,
        )?;
    }
    scene.footer(&edited, b"Ln 2, Col 1  Modified")?;
    check(
        &edited,
        &[(
            scene.point(area.x, area.y + ROW_HEIGHT + 4),
            ACCENT,
            "the editor caret at the start of the second line",
        )],
    )?;

    // The clipboard (docs/adr/gui-clipboard.md): Ctrl+A and Ctrl+C copy
    // the text, Ctrl+V pastes it on a new line, Shift+Home and Ctrl+X cut
    // the last word, and Shift+Left selects a line break.
    guest.keys(&["ctrl-a", "ctrl-c"])?;
    wait_for(guest, " copied 11 bytes\r\n")?;
    guest.keys(&["end", "ret", "ctrl-v"])?;
    wait_for(guest, " pasted 11 bytes\r\n")?;
    guest.keys(&["shift-home", "ctrl-x"])?;
    wait_for(guest, " copied 5 bytes\r\n")?;
    guest.keys(&["shift-left"])?;
    settle(guest)?;
    let clipped = disk.with_extension("desktop-editor-clipboard.ppm");
    capture(guest, &clipped)?;
    for (row, text) in [b"hello".as_slice(), b"world", b"hello"]
        .into_iter()
        .enumerate()
    {
        scene.text(
            &clipped,
            (area.x + 1, area.y + row * ROW_HEIGHT + 2),
            text,
            BODY,
            FILE_PANEL,
        )?;
    }
    scene.footer(&clipped, b"Ln 3, Col 6  1 selected  Modified")?;
    check(
        &clipped,
        &[
            (
                scene.point(area.x + 2 + 5 * CELL_WIDTH, area.y + 2 * ROW_HEIGHT),
                SELECTION,
                "the selected line break after the pasted hello",
            ),
            (
                scene.point(area.x + 2 + 5 * CELL_WIDTH, area.y + ROW_HEIGHT),
                FILE_PANEL,
                "the unselected end of the first world",
            ),
        ],
    )?;
    // Undo and redo (docs/adr/gui-undo-wheel.md): Ctrl+Z brings back the
    // cut word with the caret after it, Ctrl+Shift+Z cuts it again.
    guest.keys(&["right", "ctrl-z"])?;
    settle(guest)?;
    let undone = disk.with_extension("desktop-editor-undo.ppm");
    capture(guest, &undone)?;
    scene.check_editor_rows(&undone, &[b"hello", b"world", b"hello", b"world"])?;
    scene.footer(&undone, b"Ln 4, Col 6  Modified")?;
    guest.keys(&["ctrl-shift-z"])?;
    settle(guest)?;
    let redone = disk.with_extension("desktop-editor-redo.ppm");
    capture(guest, &redone)?;
    scene.check_editor_rows(&redone, &[b"hello", b"world", b"hello"])?;
    scene.footer(&redone, b"Ln 4, Col 1  Modified")?;
    check(
        &redone,
        &[(
            scene.point(area.x + 2, area.y + 3 * ROW_HEIGHT + 4),
            FILE_PANEL,
            "the empty fourth line after redo",
        )],
    )?;
    // Ctrl+Y undid nothing new: it has nothing to redo.
    guest.keys(&["ctrl-y"])?;

    // Closing with unsaved changes asks for a second Close.
    scene.click(guest, scene.layout.close_text)?;
    let guarded = disk.with_extension("desktop-editor-unsaved.ppm");
    capture(guest, &guarded)?;
    scene.footer(&guarded, b"Unsaved. Close again to discard")?;

    scene.click(guest, scene.layout.save_text)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let saved = disk.with_extension("desktop-editor-saved.ppm");
    capture(guest, &saved)?;
    scene.footer(&saved, b"Saved")?;

    scene.click(guest, scene.layout.close_text)?;
    move_to(guest, &mut scene.cursor, (20, 20))?;
    settle(guest)?;
    let preview = disk.with_extension("desktop-editor-preview.ppm");
    capture(guest, &preview)?;
    scene.check_row(&preview, 0, b"hello", CONSOLE)?;
    scene.check_row(&preview, 1, b"world", CONSOLE)?;
    scene.check_row(&preview, 2, b"hello", CONSOLE)?;
    scene.click(guest, scene.layout.back)?;
    println!("Desktop editor: typing, caret, unsaved-close guard, save and reopen verified.");
    println!(
        "Desktop editor: select all, copy, paste, Shift selection and cut through the clipboard verified."
    );
    println!("Desktop editor: Ctrl+Z undid the cut and Ctrl+Shift+Z redid it.");
    Ok(())
}

fn exercise_file_widgets(guest: &mut Guest, disk: &Path, scene: &mut FilesScene) -> Result<()> {
    let new_folder = scene.layout.button(Action::NewFolder);
    let new_file = scene.layout.button(Action::NewFile);
    let folder_pixel = scene.point(new_folder.x + 1, new_folder.y + 1);
    let file_pixel = scene.point(new_file.x + 1, new_file.y + 1);
    scene.aim(guest, new_folder)?;
    settle(guest)?;
    let hovered = disk.with_extension("desktop-widgets-hover.ppm");
    capture(guest, &hovered)?;
    check(
        &hovered,
        &[(folder_pixel, FILE_BUTTON_HOVER, "the hovered folder button")],
    )?;

    guest.send(b"mouse_button 1\n")?;
    settle(guest)?;
    let pressed = disk.with_extension("desktop-widgets-pressed.ppm");
    capture(guest, &pressed)?;
    check(
        &pressed,
        &[(
            folder_pixel,
            FILE_BUTTON_PRESSED,
            "the pressed folder button",
        )],
    )?;

    scene.aim(guest, new_file)?;
    guest.send(b"mouse_button 0\n")?;
    settle(guest)?;
    let cancelled = disk.with_extension("desktop-widgets-cancelled.ppm");
    capture(guest, &cancelled)?;
    check(
        &cancelled,
        &[
            (folder_pixel, FILE_BUTTON, "the released folder button"),
            (
                file_pixel,
                FILE_BUTTON_HOVER,
                "the other button under the pointer",
            ),
        ],
    )?;
    scene.check_row(&cancelled, 0, b"readme.txt", CONSOLE)?;
    println!("Desktop widgets: hover, press and drag-off cancellation verified.");
    Ok(())
}

fn test_files_reboot(disk: &Path, backing: &Path) -> Result<()> {
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-files-reboot", true)?;
    guest.prompt(1)?;
    let mut scene = open_files(&mut guest)?;
    let reopened = disk.with_extension("desktop-files-reboot.ppm");
    capture(&mut guest, &reopened)?;
    scene.path(&reopened, b"/data")?;
    scene.check_row(&reopened, 0, b"guide.txt", CONSOLE)?;
    scene.check_row(&reopened, 2, b"work", CONSOLE)?;

    scene.row(&mut guest, 2)?;
    scene.action(&mut guest, Action::Open)?;
    move_to(&mut guest, &mut scene.cursor, (20, 20))?;
    let folder = disk.with_extension("desktop-files-folder-reboot.ppm");
    capture(&mut guest, &folder)?;
    scene.path(&folder, b"/data/work")?;
    scene.check_row(&folder, 0, b"keep", CONSOLE)?;
    scene.check_row(&folder, 1, b"new.txt", CONSOLE)?;
    guest.keys(&["esc"])?;
    guest.prompt(2)?;
    type_line(&mut guest, "halt")?;
    guest.exit(59)?;

    let mut volume = vfs_disk::open(backing)?;
    if volume.lookup(["readme.txt"]) != Err(nova_abi::storage::data::Error::NotFound) {
        return Err("the old filename remains on the volume".into());
    }
    let read = |error| format!("read Files backing volume: {error:?}");
    let renamed = volume.lookup(["guide.txt"]).map_err(read)?;
    let created = volume.lookup(["work", "new.txt"]).map_err(read)?;
    let expected = b"mounted file\nsecond row\n";
    let mut actual = [0; 64];
    let count = volume.read_at(renamed.id, 0, &mut actual).map_err(read)?;
    let mut edited = [0; 64];
    let edited_count = volume.read_at(created.id, 0, &mut edited).map_err(read)?;
    if created.kind != Kind::File || &actual[..count] != expected {
        return Err("the Files mutations did not preserve the expected volume contents".into());
    }
    if &edited[..edited_count] != b"hello\nworld\nhello\n"
        || volume.lookup(["work", "new.txt.saving"])
            != Err(nova_abi::storage::data::Error::NotFound)
    {
        return Err("the editor did not replace new.txt with the saved text".into());
    }
    if volume.lookup(["work", "old.txt"]) != Err(nova_abi::storage::data::Error::NotFound)
        || volume.lookup(["work", "keep", "inner.txt"]).is_err()
    {
        return Err("Files did not delete old.txt or removed a non-empty folder".into());
    }
    println!(
        "Desktop Files: create, rename, collision, preview, edit and persistence verified after reboot."
    );
    Ok(())
}

pub fn test_settings(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-settings-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create(&backing, vfs_disk::Format::Raw)?;

    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-settings", true)?;
    let layout = open_settings_session(&mut guest, "Default (default in use)")?;
    let (model, mut cursor) = settings_scene(&layout)?;
    let initial = disk.with_extension("desktop-settings-default.ppm");
    capture(&mut guest, &initial)?;
    check_appearance(&initial, &layout, DESK, ACCENT)?;
    open_settings(&mut guest, &model, &mut cursor)?;
    click_at(
        &mut guest,
        &mut cursor,
        center(model.theme_choice(Theme::Contrast)),
    )?;
    wait_for(
        &mut guest,
        "Desktop: appearance Contrast (saved to disk)\r\n",
    )?;
    move_to(&mut guest, &mut cursor, (20, 20))?;
    let changed = disk.with_extension("desktop-settings-contrast.ppm");
    capture(&mut guest, &changed)?;
    check_appearance(&changed, &layout, [0, 0, 0], [0xff, 0xe8, 0x52])?;
    check_settings_status(&changed, &model, layout.title / 12, b"SAVED TO DISK")?;
    finish_settings(&mut guest)?;

    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-settings-reboot", true)?;
    let layout = open_settings_session(&mut guest, "Contrast (saved to disk)")?;
    let restored = disk.with_extension("desktop-settings-reboot.ppm");
    capture(&mut guest, &restored)?;
    check_appearance(&restored, &layout, [0, 0, 0], [0xff, 0xe8, 0x52])?;
    let (model, mut cursor) = settings_scene(&layout)?;
    open_settings(&mut guest, &model, &mut cursor)?;
    guest.keys(&["1"])?;
    wait_for(
        &mut guest,
        "Desktop: appearance Default (saved to disk)\r\n",
    )?;
    finish_settings(&mut guest)?;

    let mut volume = vfs_disk::open(&backing)?;
    if desktop_settings::load(&mut volume) != Ok(Theme::Default) {
        return Err(
            "the keyboard-selected default theme was not saved to the backing volume".into(),
        );
    }

    let command = qemu(disk, 128)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-settings-session", true)?;
    let layout = open_settings_session(&mut guest, "Default (default in use)")?;
    let (model, mut cursor) = settings_scene(&layout)?;
    open_settings(&mut guest, &model, &mut cursor)?;
    guest.keys(&["2"])?;
    wait_for(
        &mut guest,
        "Desktop: appearance Contrast (session only)\r\n",
    )?;
    move_to(&mut guest, &mut cursor, (20, 20))?;
    let session = disk.with_extension("desktop-settings-session.ppm");
    capture(&mut guest, &session)?;
    check_appearance(&session, &layout, [0, 0, 0], [0xff, 0xe8, 0x52])?;
    check_settings_status(&session, &model, layout.title / 12, b"SESSION ONLY")?;
    finish_settings(&mut guest)?;
    println!(
        "Desktop Settings: contrast, client denial, reboot persistence and diskless fallback verified."
    );
    Ok(())
}

fn open_settings_session(guest: &mut Guest, appearance: &str) -> Result<Layout> {
    guest.prompt(1)?;
    type_line(guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 1)?;
    wait_for(guest, &format!("Desktop: appearance {appearance}\r\n"))?;
    wait_for(guest, "Desktop client: theme load and save denied.\r\n")?;
    wait_for(guest, "Desktop: window 2 frame 1\r\n")?;
    parse_layout(&trace)
}

fn settings_scene(layout: &Layout) -> Result<(Desktop, (i64, i64))> {
    let model = Desktop::new(desktop::geometry(
        layout.screen.0 as usize,
        layout.screen.1 as usize,
        (layout.title / 12) as usize,
    ))
    .ok_or("invalid desktop geometry for Settings")?;
    Ok((model, layout.cursor))
}

fn center(rect: Rect) -> (i64, i64) {
    (
        (rect.x + rect.width / 2) as i64,
        (rect.y + rect.height / 2) as i64,
    )
}

fn open_settings(guest: &mut Guest, model: &Desktop, cursor: &mut (i64, i64)) -> Result<()> {
    click_at(guest, cursor, center(model.settings_button()))?;
    wait_for(guest, "Desktop: settings opened\r\n")
}

fn finish_settings(guest: &mut Guest) -> Result<()> {
    guest.keys(&["esc"])?;
    wait_for(guest, "Desktop: settings dismissed\r\n")?;
    guest.keys(&["esc"])?;
    guest.prompt(2)?;
    type_line(guest, "halt")?;
    guest.exit(59)?;
    Ok(())
}

fn check_appearance(
    image: &Path,
    layout: &Layout,
    background: [u8; 3],
    focused: [u8; 3],
) -> Result<()> {
    check(
        image,
        &[
            ((2, 2), background, "the desktop background"),
            (
                (
                    layout.second.0 + layout.size.0 / 2,
                    layout.second.1 + layout.title / 2,
                ),
                focused,
                "the focused window title",
            ),
        ],
    )
}

fn check_settings_status(image: &Path, model: &Desktop, scale: i64, status: &[u8]) -> Result<()> {
    let row = model.theme_choice(Theme::Contrast);
    check_gui_text(
        image,
        (
            row.x as i64 + 3 * scale,
            (row.y + row.height) as i64 + (row.height as i64 - 7 * scale) / 2,
        ),
        scale,
        status,
        [0xff; 3],
        BORDER,
    )
}

/// Exercise recovery with today's desktop clients and settings in one guest.
pub fn test_recovery(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-recovery-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    window_data_disk(&backing)?;
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-recovery", true)?;
    guest.prompt(1)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(95);

    const START: &str = "Starting desktop.";
    const FAULT_RESTART: &str = "Desktop faulted; restarting (1 of 2).";
    const RETRY_FIRST: &str = "Desktop reported a recoverable error; restarting (1 of 2).";
    const RETRY_SECOND: &str = "Desktop reported a recoverable error; restarting (2 of 2).";
    const FALLBACK: &str = "Desktop reported a recoverable error and could not restart.";
    const FAULT: &str = "User FAULT: task=5 vector=6";
    const EXIT: &str = " status=2 rsp0=verified";
    const CONTRAST: &str = "Desktop: appearance Contrast (saved to disk)";

    type_line(&mut guest, "run desktop")?;
    let initial = recovery_desktop(
        &mut guest,
        1,
        START,
        "Desktop: appearance Default (default in use)",
    )?;
    let (model, mut cursor) = settings_scene(&initial)?;
    open_settings(&mut guest, &model, &mut cursor)?;
    guest.keys(&["2"])?;
    wait_for(&mut guest, CONTRAST)?;
    guest.keys(&["esc"])?;
    wait_for(&mut guest, "Desktop: settings dismissed\r\n")?;

    let mut files = open_files_window(&mut guest, &initial, cursor, 1)?;
    files.action(&mut guest, Action::NewFolder)?;
    type_line(&mut guest, "recovered")?;
    settle(&mut guest)?;
    let saved = disk.with_extension("desktop-recovery-created.ppm");
    capture(&mut guest, &saved)?;
    files.footer(&saved, b"Folder created")?;

    guest.keys(&["grave_accent"])?;
    check_recovery_boundary(&mut guest, 1, FAULT, FAULT_RESTART, 3)?;
    let restored = recovery_desktop(&mut guest, 2, FAULT_RESTART, CONTRAST)?;
    let desktop = disk.with_extension("desktop-recovery-restored.ppm");
    capture(&mut guest, &desktop)?;
    check_appearance(&desktop, &restored, [0, 0, 0], [0xff, 0xe8, 0x52])?;

    let mut files = open_files_window(&mut guest, &restored, restored.cursor, 2)?;
    files.row(&mut guest, 1)?;
    files.action(&mut guest, Action::Open)?;
    move_to(&mut guest, &mut files.cursor, (20, 20))?;
    let reopened = disk.with_extension("desktop-recovery-files.ppm");
    capture(&mut guest, &reopened)?;
    files.path(&reopened, b"/data/recovered")?;

    guest.keys(&["shift-grave_accent"])?;
    check_recovery_boundary(&mut guest, 2, EXIT, RETRY_SECOND, 3)?;
    recovery_desktop(&mut guest, 3, RETRY_SECOND, CONTRAST)?;
    guest.keys(&["shift-grave_accent"])?;
    check_recovery_boundary(&mut guest, 3, EXIT, FALLBACK, 2)?;
    let trace = guest.prompt(2)?;
    let (_, console) = trace
        .split_once(FALLBACK)
        .ok_or("missing fallback report")?;
    if trace.matches("Escape closes.").count() != 3
        || !console.contains("Type help for console commands, or run desktop to try again.")
        || console.contains("Display attach:")
    {
        return Err(format!(
            "the failed desktop did not return to its console. See {}",
            guest.log.display()
        )
        .into());
    }

    type_line(&mut guest, "version")?;
    let trace = guest.prompt(3)?;
    if !trace
        .rsplit_once(FALLBACK)
        .is_some_and(|(_, rest)| rest.contains("Version: NovaOS "))
    {
        return Err("the fallback console did not run the keyboard command".into());
    }
    let screen = disk.with_extension("desktop-recovery-console.ppm");
    capture(&mut guest, &screen)?;
    check(
        &screen,
        &[
            ((0, 0), ACCENT, "the recovered console accent"),
            ((2, 8), CONSOLE, "the recovered console margin"),
        ],
    )?;

    type_line(&mut guest, "run desktop")?;
    recovery_desktop(&mut guest, 4, START, CONTRAST)?;
    guest.keys(&["shift-grave_accent"])?;
    check_recovery_boundary(&mut guest, 4, EXIT, RETRY_FIRST, 2)?;
    recovery_desktop(&mut guest, 5, RETRY_FIRST, CONTRAST)?;
    guest.keys(&["esc"])?;
    let trace = guest.prompt(4)?;
    if !trace
        .rsplit_once(RETRY_FIRST)
        .is_some_and(|(_, rest)| rest.contains("\r\nDesktop closed.\r\n"))
    {
        return Err("the desktop did not close normally after a fresh retry".into());
    }
    type_line(&mut guest, "halt")?;
    guest.exit(59)?;
    println!(
        "Desktop recovery: both failure paths, restored theme and Files, cleanup, console input and fresh budget verified."
    );
    Ok(())
}

fn recovery_desktop(
    guest: &mut Guest,
    run: usize,
    started: &str,
    appearance: &str,
) -> Result<Layout> {
    let trace = guest.prompt_text("Escape closes.\r\n", run)?;
    let (_, session) = trace
        .rsplit_once(started)
        .ok_or("missing desktop startup report")?;
    if !session.contains(appearance) {
        return Err(format!(
            "desktop run {run} did not restore its appearance. See {}",
            guest.log.display()
        )
        .into());
    }
    for window in 1..=2 {
        wait_after(
            guest,
            "Escape closes.",
            run,
            &format!("Desktop: window {window} frame 1\r\n"),
        )?;
    }
    parse_layout(session)
}

fn check_recovery_boundary(
    guest: &mut Guest,
    run: usize,
    failure: &str,
    report: &str,
    children: usize,
) -> Result<()> {
    wait_after(guest, "Escape closes.", run, report)?;
    let trace = guest.trace()?;
    let (start, _) = trace
        .match_indices("Escape closes.")
        .nth(run - 1)
        .ok_or("missing failed desktop run")?;
    let (before, _) = trace[start..]
        .split_once(report)
        .ok_or("missing desktop recovery report")?;
    let released = before.matches("Display release: task=5").count();
    let cancelled = before.matches("Task cancel: ").count();
    let destroyed = before.matches("Buffer destroy: ").count();
    if !before.contains(failure)
        || before.contains("Display attach:")
        || (released, cancelled, destroyed) != (1, children, children)
    {
        return Err(format!(
            "desktop run {run} had {released} display releases, {cancelled} child cancellations and {destroyed} destroyed buffers before recovery. See {}",
            guest.log.display(),
        ).into());
    }
    Ok(())
}

pub fn test_apps(disk: &Path) -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-apps-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create(&backing, vfs_disk::Format::Raw)?;
    for (source, name, executable) in [
        ("window.npkg", "pocket-notes", "nova-notes"),
        ("plain.npkg", "quiet-tool", "nova-echo"),
        ("staged.npkg", "staged-notes", "nova-notes"),
    ] {
        let executable = artifact(executable, Some("desktop-fault-probe"));
        let bytes = package::encode(&executable, name, Version(1, 0, 0))?;
        vfs_disk::put_binary(&backing, source, &bytes)?;
    }
    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-apps", true)?;
    guest.prompt(1)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(100);

    type_line(&mut guest, "run shell")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    for (index, source) in ["window.npkg", "plain.npkg"].into_iter().enumerate() {
        type_line(&mut guest, &format!("pkg install {source}"))?;
        let trace = guest.prompt_text(SHELL_PROMPT, index + 2)?;
        if trace.matches("Package installed.").count() != index + 1 {
            return Err(format!("could not install {source}. See {}", guest.log.display()).into());
        }
    }
    type_line(&mut guest, "exit")?;
    guest.prompt(2)?;
    type_line(&mut guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 1)?;
    let (_, session) = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?;
    let layout = parse_layout(session)?;
    let scale = layout.title / 12;
    wait_for(
        &mut guest,
        "Desktop package scope: raw launch and mutations denied.\r\n",
    )?;
    wait_for(
        &mut guest,
        "Desktop client: package list and launch denied.\r\n",
    )?;
    wait_for(&mut guest, "Desktop: window 2 frame 1\r\n")?;
    let (mut model, mut cursor) = settings_scene(&layout)?;
    model.enable_notes();
    model.enable_terminal();
    model.enable_files();
    model.set_installed_apps(
        InstalledApps::decode(b"pocket-notes 1.0.0\nquiet-tool 1.0.0\n").expect("fixture registry"),
    );
    let pocket = App::Installed(0);
    let quiet = App::Installed(1);

    open_installed_apps(&mut guest, &mut model, &mut cursor, 1)?;
    move_to(&mut guest, &mut cursor, (20, 20))?;
    let menu = disk.with_extension("desktop-installed-apps.ppm");
    capture(&mut guest, &menu)?;
    for (app, label) in [(pocket, b"pocket-notes".as_slice()), (quiet, b"quiet-tool")] {
        let row = model.launcher_item(app);
        check_gui_text(
            &menu,
            (
                row.x as i64 + 3 * scale,
                row.y as i64 + (row.height as i64 - 7 * scale) / 2,
            ),
            scale,
            label,
            [0xff; 3],
            [0x32, 0x44, 0x58],
        )?;
    }
    let back = model.launcher_link(Target::LauncherBack);
    check(
        &menu,
        &[(
            ((back.x + 1) as i64, back.y as i64 - layout.title / 6 - 1),
            DESK,
            "the area above the installed package list; the staged package has no row",
        )],
    )?;
    let row = model.launcher_item(pocket);
    click_apps(&mut guest, &mut model, &mut cursor, row)?;
    wait_for(&mut guest, "Task spawn: id=5 executable=disk ")?;
    wait_for(&mut guest, "Desktop: window 3 frame 1\r\n")?;
    guest.keys(&["p", "a", "c", "k"])?;
    move_to(&mut guest, &mut cursor, (20, 20))?;
    settle(&mut guest)?;
    let window = disk.with_extension("desktop-installed-window.ppm");
    capture(&mut guest, &window)?;
    let frame = model.window(2).frame;
    check_gui_text(
        &window,
        (
            frame.x as i64 + 4 * scale,
            frame.y as i64 + (layout.title - 7 * scale + 1) / 2,
        ),
        scale,
        b"pocket-notes",
        CONSOLE,
        ACCENT,
    )?;
    check_gui_text(
        &window,
        (
            frame.x as i64 + 5 * scale,
            frame.y as i64 + layout.title + 16 * scale,
        ),
        scale,
        b"pack",
        CLIENT_TEXT[1],
        CLIENT_BACKGROUNDS[1],
    )?;
    let close = model.control(2, Control::Close);
    click_apps(&mut guest, &mut model, &mut cursor, close)?;
    wait_for(&mut guest, "Desktop client collected: id=5")?;

    open_installed_apps(&mut guest, &mut model, &mut cursor, 2)?;
    let row = model.launcher_item(quiet);
    click_apps(&mut guest, &mut model, &mut cursor, row)?;
    wait_for(&mut guest, "Task spawn: id=6 executable=disk ")?;
    wait_for(&mut guest, "Task wait: id=6 collected")?;
    wait_for(
        &mut guest,
        "Desktop: installed app quiet-tool ended (0)\r\n",
    )?;
    let ended = disk.with_extension("desktop-installed-no-window.ppm");
    capture(&mut guest, &ended)?;
    check_gui_text(
        &ended,
        (
            frame.x as i64 + 4 * scale,
            frame.y as i64 + layout.title + 4 * scale,
        ),
        scale,
        b"No graphical window",
        CONSOLE,
        BODY,
    )?;
    let close = model.control(2, Control::Close);
    click_apps(&mut guest, &mut model, &mut cursor, close)?;
    guest.prompt_text("Desktop: window 3 closed\r\n", 2)?;
    guest.keys(&["esc"])?;
    guest.prompt(3)?;
    type_line(&mut guest, "halt")?;
    guest.exit(59)?;
    println!(
        "Installed Apps: registered packages, graphical launch, client cleanup and console-only exit verified."
    );
    Ok(())
}

/// Verify the externally built SDK package on a regular console image.
/// Boot the image whose loader entry carries `cmdline: desktop`. The
/// session must start without console input, and leaving it must return to
/// the boot prompt.
pub fn test_boot(disk: &Path) -> Result<()> {
    let mut guest = Guest::start_configured(qemu(disk, 128)?, disk, "desktop-boot", true)?;
    guest.deadline = std::time::Instant::now() + Duration::from_secs(60);
    wait_for(&mut guest, "Desktop: clock ")?;
    let trace = guest.trace()?;
    if !trace.contains("Boot option desktop. Starting desktop.\r\n")
        || trace.contains("nova> ")
        || trace.contains("Desktop: window 1 opened")
    {
        return Err(format!(
            "the desktop boot did not start an empty session before the prompt. See {}",
            guest.log.display()
        )
        .into());
    }
    guest.keys(&["f10", "end", "ret"])?;
    wait_for(&mut guest, "Desktop: exit to console\r\n")?;
    guest.prompt(1)?;
    type_line(&mut guest, "halt")?;
    guest.prompt_text("Halting NovaOS.\r\n", 1)?;
    // The regular console halts the processor. Stop QEMU from its monitor.
    guest.send(b"quit\n")?;
    guest.exit(0)?;
    println!("Desktop boot: loader option started the session and Exit returned to nova>.");
    Ok(())
}

pub fn test_sdk(disk: &Path, package: &[u8], expect_current_example: bool) -> Result<()> {
    use crate::window_sdk::EXAMPLE_NAME;

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let backing = disk.with_extension(format!("desktop-sdk-{nonce}.img"));
    let _scratch = Scratch::new(&backing);
    vfs_disk::create(&backing, vfs_disk::Format::Raw)?;
    vfs_disk::put_binary(&backing, "sdk-window.npkg", package)?;
    let mut unsupported = package.to_vec();
    // The native package header stores the 16-bit application ABI at byte 8.
    unsupported[8..10].copy_from_slice(&2_u16.to_le_bytes());
    vfs_disk::put_binary(&backing, "wrong-abi.npkg", &unsupported)?;

    let mut command = qemu(disk, 128)?;
    storage::attach_vfs(&mut command, &backing)?;
    let mut guest = Guest::start_configured(command, disk, "desktop-sdk", true)?;
    guest.prompt(1)?;
    guest.keys(&["f10"])?;
    type_line(&mut guest, "run shell")?;
    guest.prompt_text(SHELL_PROMPT, 1)?;
    type_line(&mut guest, "pkg install wrong-abi.npkg")?;
    let trace = guest.prompt_text(SHELL_PROMPT, 2)?;
    if !trace.contains("Invalid executable.\r\n") || trace.contains("Package installed.") {
        return Err(format!(
            "the shell did not reject the incompatible ABI. See {}",
            guest.log.display()
        )
        .into());
    }
    type_line(&mut guest, "pkg install sdk-window.npkg")?;
    let trace = guest.prompt_text(SHELL_PROMPT, 3)?;
    if !trace.contains("Package installed.\r\n") {
        return Err(format!(
            "the shell did not install the SDK package. See {}",
            guest.log.display()
        )
        .into());
    }
    type_line(&mut guest, "exit")?;
    guest.prompt(2)?;
    type_line(&mut guest, "run desktop")?;
    let trace = guest.prompt_text("Escape closes.\r\n", 1)?;
    let layout = parse_layout(&trace)?;
    let (mut model, mut cursor) = settings_scene(&layout)?;
    model.enable_notes();
    model.enable_terminal();
    model.enable_files();
    model.start_session();
    let registry = format!("{EXAMPLE_NAME} 1.0.0\n");
    model.set_installed_apps(
        InstalledApps::decode(registry.as_bytes()).expect("SDK fixture registry"),
    );
    let scale = layout.title / 12;
    test_session_start(&mut guest, disk, &mut model, scale)?;
    guest.keys(&["f10", "z", "down", "alt-tab", "alt-f4", "esc"])?;
    wait_for(&mut guest, "Desktop: launcher dismissed\r\n")?;
    // The session opens Notes from the keyboard launcher as window 1.
    guest.keys(&["f10"])?;
    guest.prompt_text("Desktop: launcher opened\r\n", 2)?;
    model.launcher_key(Key::Navigation(NavigationKey::Menu));
    guest.keys(&["ret"])?;
    model.launcher_key(Key::Byte(b'\r'));
    wait_for(&mut guest, "Desktop: window 1 opened\r\n")?;
    wait_for(&mut guest, "Desktop: window 1 frame 1\r\n")?;
    let notes = model.window(0).frame;
    let notes_text = (
        notes.x as i64 + 5 * scale,
        notes.y as i64 + layout.title + 16 * scale,
    );
    guest.keys(&["t"])?;
    wait_for(&mut guest, "Desktop: window 1 frame 2\r\n")?;
    let resumed = disk.with_extension("desktop-sdk-menu-dismissed.ppm");
    capture(&mut guest, &resumed)?;
    check_gui_text(
        &resumed,
        notes_text,
        scale,
        b"t ",
        CLIENT_TEXT[1],
        CLIENT_BACKGROUNDS[1],
    )?;
    // Escape belongs to the focused window in a session.
    guest.keys(&["esc"])?;
    settle(&mut guest)?;
    if guest.trace()?.contains("Desktop closed") {
        return Err("Escape closed the session instead of reaching Notes".into());
    }

    // Up wraps from the first row to Exit to Console, then Installed Apps.
    guest.keys(&["f10", "up", "up"])?;
    guest.prompt_text("Desktop: launcher opened\r\n", 3)?;
    model.launcher_key(Key::Navigation(NavigationKey::Menu));
    model.launcher_key(Key::Navigation(NavigationKey::Up));
    model.launcher_key(Key::Navigation(NavigationKey::Up));
    let installed = model.launcher_link(Target::BrowseInstalled);
    settle(&mut guest)?;
    let selected = disk.with_extension("desktop-sdk-keyboard-menu.ppm");
    capture(&mut guest, &selected)?;
    check(
        &selected,
        &[
            (
                (installed.x as i64, (installed.y + 3) as i64),
                ACCENT,
                "the keyboard selection stripe",
            ),
            (
                (installed.x as i64 + 2 * scale, (installed.y + 3) as i64),
                [0x2b, 0x53, 0x59],
                "the selected Installed Apps link",
            ),
        ],
    )?;
    guest.keys(&["ret"])?;
    model.launcher_key(Key::Byte(b'\r'));
    wait_for(&mut guest, "Desktop: installed apps page 1\r\n")?;
    guest.keys(&["ret"])?;
    model.launcher_key(Key::Byte(b'\r'));
    wait_for(&mut guest, " executable=disk ")?;
    let sdk_task = guest
        .trace()?
        .rsplit_once("Starting desktop.")
        .ok_or("missing SDK desktop run")?
        .1
        .lines()
        .find_map(|line| {
            line.strip_prefix("Task spawn: id=")?
                .split_once(" executable=disk ")
                .map(|(id, _)| id.to_owned())
        })
        .ok_or("the SDK package spawn was not reported")?;
    wait_for(&mut guest, "Desktop: window 2 frame 1\r\n")?;

    let configured = guest
        .trace()?
        .contains("Desktop: window 2 applied startup options\r\n");
    if expect_current_example && !configured {
        return Err("the rebuilt SDK example did not configure its window".into());
    }
    let title = if configured {
        model.configure_window(
            1,
            WindowOptions {
                title: WindowTitle::new("SDK Counter"),
                preferred_extent: Extent::new(260, 116),
            },
            scale as usize,
        );
        wait_after(
            &mut guest,
            "Desktop: window 2 surface 260x116\r\n",
            1,
            "Desktop: window 2 frame ",
        )?;
        b"SDK Counter".as_slice()
    } else {
        EXAMPLE_NAME.as_bytes()
    };
    let frame = model.window(1).frame;
    let pixel = |x: i64, y: i64| {
        (
            frame.x as i64 + (x + 1) * scale,
            frame.y as i64 + layout.title + y * scale,
        )
    };
    let initial = disk.with_extension("desktop-sdk-initial.ppm");
    capture(&mut guest, &initial)?;
    check_sdk_text(&initial, pixel(8, 8), scale, b"WINDOW SDK")?;
    check_sdk_text(&initial, pixel(8, 24), scale, b"COUNT 00")?;

    guest.keys(&["spc"])?;
    settle(&mut guest)?;
    let keyboard = disk.with_extension("desktop-sdk-keyboard.ppm");
    capture(&mut guest, &keyboard)?;
    check_sdk_text(&keyboard, pixel(8, 24), scale, b"COUNT 01")?;

    click_at(&mut guest, &mut cursor, pixel(30, 49))?;
    move_to(&mut guest, &mut cursor, (20, 20))?;
    settle(&mut guest)?;
    let clicked = disk.with_extension("desktop-sdk-window.ppm");
    capture(&mut guest, &clicked)?;
    check_sdk_text(&clicked, pixel(8, 24), scale, b"COUNT 02")?;
    check_gui_text(
        &clicked,
        (
            frame.x as i64 + 4 * scale,
            frame.y as i64 + (layout.title - 7 * scale + 1) / 2,
        ),
        scale,
        title,
        CONSOLE,
        ACCENT,
    )?;

    if configured {
        let task = model.task_button(1);
        check_gui_text(
            &clicked,
            (
                task.x as i64 + 3 * scale,
                (task.y + (task.height - 7 * scale as usize) / 2) as i64,
            ),
            scale,
            b"sdk-",
            [0xff, 0xff, 0xff],
            [0x2b, 0x53, 0x59],
        )?;
        let maximize = model.control(1, Control::Maximize);
        click_apps(&mut guest, &mut model, &mut cursor, maximize)?;
        let extent = desktop::body_extent(&model, 1, scale as usize)
            .ok_or("the maximized SDK window has no drawable extent")?;
        let (width, height) = extent.size();
        let surface = format!("Desktop: window 2 surface {width}x{height}\r\n");
        wait_after(&mut guest, &surface, 1, "Desktop: window 2 frame ")?;
        move_to(
            &mut guest,
            &mut cursor,
            (layout.screen.0 - 20, layout.screen.1 - 8),
        )?;
        settle(&mut guest)?;
        let maximized = disk.with_extension("desktop-sdk-maximized.ppm");
        capture(&mut guest, &maximized)?;
        check_sdk_text(
            &maximized,
            (9 * scale, layout.title + 24 * scale),
            scale,
            b"COUNT 02",
        )?;
    }

    test_sdk_window_shortcuts(
        &mut guest,
        disk,
        &layout,
        &mut model,
        &mut cursor,
        notes_text,
    )?;
    test_sdk_window_menu(&mut guest, disk, &layout, &mut model, &mut cursor)?;
    wait_for(&mut guest, "Desktop: window 2 closed\r\n")?;
    let trace = guest.trace()?;
    let graceful = trace.contains("Desktop: window 2 closing\r\n");
    let collected_by_desktop = format!("Desktop client collected: id={sdk_task}");
    if graceful {
        let callback = trace.find("Window SDK: close callback, count 2\r\n");
        let collected = trace.find(&format!("Task wait: id={sdk_task} collected"));
        // The exit line names the client's task slot, which is paged and
        // differs from its child id (docs/adr/kernel-task-pool.md).
        let exited = matches!((callback, collected), (Some(callback), Some(collected)) if callback < collected
        && trace[callback..collected].lines().any(|line| {
            line.starts_with("Task ") && line.contains(" exit: ") && line.contains(" status=0 ")
        }));
        if !matches!((callback, collected), (Some(callback), Some(collected)) if callback < collected)
            || !exited
            || trace.contains(&collected_by_desktop)
        {
            return Err(
                "the SDK callback did not run before the client exited and was collected".into(),
            );
        }
    } else if expect_current_example || !trace.contains(&collected_by_desktop) {
        return Err("the SDK window did not exercise its expected close path".into());
    }
    test_session_files_escape(&mut guest, disk, &mut model, scale)?;
    test_session_terminal_programs(&mut guest, &mut model)?;
    guest.keys(&["f10", "end", "ret"])?;
    wait_for(&mut guest, "Desktop: exit to console\r\n")?;
    guest.prompt(3)?;
    type_line(&mut guest, "halt")?;
    guest.prompt_text("Halting NovaOS.\r\n", 1)?;
    // The regular console halts the processor. Stop QEMU from its monitor.
    guest.send(b"quit\n")?;
    guest.exit(0)?;
    println!("Desktop session: empty workspace, packed taskbar and UTC clock verified.");
    println!("Desktop session: Escape reaches the window and Apps exits to the console.");
    println!(
        "Window SDK: Apps keyboard launch, window shortcuts, package ABI refusal, client keyboard and pointer verified."
    );
    println!("Window SDK: verified keyboard and taskbar menus and closure while minimized.");
    println!(
        "Window SDK: verified {}.",
        if graceful {
            "close callback and clean exit"
        } else {
            "legacy immediate close"
        }
    );
    if configured {
        println!(
            "Window SDK: initial title and extent, package identity and user maximize verified."
        );
    }
    Ok(())
}

fn test_sdk_window_shortcuts(
    guest: &mut Guest,
    disk: &Path,
    layout: &Layout,
    model: &mut Desktop,
    cursor: &mut (i64, i64),
    notes_text: (i64, i64),
) -> Result<()> {
    let minimize = model.control(1, Control::Minimize);
    let frame = model.window(1).frame;
    click_apps(guest, model, cursor, minimize)?;
    wait_for(guest, "Desktop: window 2 minimized\r\n")?;
    guest.keys(&["alt-tab"])?;
    wait_for(guest, "Desktop: window 2 restored\r\n")?;
    model.window_shortcut(NavigationKey::NextWindow);
    guest.keys(&["alt-tab", "d", "spc"])?;
    model.window_shortcut(NavigationKey::NextWindow);
    wait_after(
        guest,
        "Desktop: window 1 activated\r\n",
        1,
        "Desktop: window 1 frame ",
    )?;
    settle(guest)?;
    let scale = layout.title / 12;
    let switched = disk.with_extension("desktop-sdk-switch-demo.ppm");
    capture(guest, &switched)?;
    check_gui_text(
        &switched,
        notes_text,
        scale,
        b"td  ",
        CLIENT_TEXT[1],
        CLIENT_BACKGROUNDS[1],
    )?;

    guest.keys(&["alt-shift-tab"])?;
    wait_for(guest, "Desktop: window 2 activated\r\n")?;
    model.window_shortcut(NavigationKey::PreviousWindow);
    settle(guest)?;
    let restored = disk.with_extension("desktop-sdk-switch-restored.ppm");
    capture(guest, &restored)?;
    check_sdk_text(
        &restored,
        (
            frame.x as i64 + 9 * scale,
            frame.y as i64 + layout.title + 24 * scale,
        ),
        scale,
        b"COUNT 02",
    )?;
    let trace = guest.trace()?;
    let session = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing SDK desktop run")?
        .1;
    // The server and both clients.
    if session.matches("Task spawn: ").count() != 3 {
        return Err("window switching must reuse both client tasks".into());
    }
    Ok(())
}

fn test_sdk_window_menu(
    guest: &mut Guest,
    disk: &Path,
    layout: &Layout,
    model: &mut Desktop,
    cursor: &mut (i64, i64),
) -> Result<()> {
    const OPEN: &str = "Desktop: window 2 menu opened\r\n";
    let menu = Key::Navigation(NavigationKey::WindowMenu);
    let enter = Key::Byte(b'\r');
    guest.keys(&["alt-spc"])?;
    wait_for(guest, OPEN)?;
    model.window_menu_key(menu);
    let minimize = model.window_menu_item(WindowMenuItem::Minimize);
    let scale = layout.title / 12;
    let keyboard = disk.with_extension("desktop-sdk-window-menu-keyboard.ppm");
    capture(guest, &keyboard)?;
    check(
        &keyboard,
        &[(
            (minimize.x as i64, minimize.y as i64 + 3),
            ACCENT,
            "the keyboard selection stripe",
        )],
    )?;
    guest.keys(&["end", "home", "ret"])?;
    model.window_menu_key(enter);
    wait_after(guest, OPEN, 1, "Desktop: window 2 minimized\r\n")?;

    let (x, y) = center(model.task_button(1));
    move_to(guest, cursor, (x, y))?;
    guest.send(b"mouse_button 2\nmouse_button 0\n")?;
    let (from_x, from_y) = model.cursor();
    model.pointer(Packet {
        dx: (x - from_x as i64) as i16,
        dy: (y - from_y as i64) as i16,
        buttons: RIGHT,
        wheel: 0,
    });
    model.pointer(Packet {
        dx: 0,
        dy: 0,
        buttons: 0,
        wheel: 0,
    });
    guest.prompt_text(OPEN, 2)?;
    let taskbar = disk.with_extension("desktop-sdk-window-menu-taskbar.ppm");
    capture(guest, &taskbar)?;
    for (item, label) in [
        (WindowMenuItem::Restore, b"RESTORE".as_slice()),
        (WindowMenuItem::Close, b"CLOSE"),
    ] {
        let row = model.window_menu_item(item);
        check_gui_text(
            &taskbar,
            (
                row.x as i64 + 3 * scale,
                row.y as i64 + (row.height as i64 - 7 * scale) / 2,
            ),
            scale,
            label,
            [0xff; 3],
            [0x32, 0x44, 0x58],
        )?;
    }
    let close = model.window_menu_item(WindowMenuItem::Close);
    click_apps(guest, model, cursor, close)?;
    wait_for(guest, "Desktop: window 2 closed\r\n")?;
    let trace = guest.trace()?;
    if trace
        .rsplit_once(OPEN)
        .ok_or("missing taskbar menu")?
        .1
        .contains("Desktop: window 2 restored")
    {
        return Err("the taskbar menu restored the window before closing it".into());
    }
    Ok(())
}

/// Open Files from the keyboard as window 2, preview the first file and
/// return to the folder with Escape.
fn test_session_files_escape(
    guest: &mut Guest,
    disk: &Path,
    model: &mut Desktop,
    scale: i64,
) -> Result<()> {
    guest.keys(&["f10", "down", "down", "ret"])?;
    for key in [
        Key::Navigation(NavigationKey::Menu),
        Key::Navigation(NavigationKey::Down),
        Key::Navigation(NavigationKey::Down),
        Key::Byte(b'\r'),
    ] {
        model.launcher_key(key);
    }
    if model.window(1).application() != App::Files {
        return Err("the model did not open Files in window 2".into());
    }
    wait_after(
        guest,
        "Desktop: window 2 opened\r\n",
        2,
        "Desktop: window 2 frame ",
    )?;
    let frame = model.window(1).frame;
    let path = (
        frame.x as i64 + scale + 4 * scale,
        frame.y as i64 + model.geometry().title as i64 + 4 * scale,
    );
    // /data holds the package store, whose registry file is read-only.
    guest.keys(&["down", "ret"])?;
    settle(guest)?;
    guest.keys(&["down", "ret"])?;
    settle(guest)?;
    let preview = disk.with_extension("desktop-session-files-preview.ppm");
    capture(guest, &preview)?;
    check_gui_text(
        &preview,
        path,
        scale,
        b"/data/system/registry",
        ACCENT,
        CONSOLE,
    )?;
    guest.keys(&["esc"])?;
    settle(guest)?;
    let folder = disk.with_extension("desktop-session-files-escape.ppm");
    capture(guest, &folder)?;
    check_gui_text(&folder, path, scale, b"/data/system ", ACCENT, CONSOLE)?;
    println!("Desktop session: Escape returns Files from a preview to its folder.");
    Ok(())
}

/// The session's Terminal runs the ordinary hello, which prints byte by
/// byte, shows its output instead of the console, and stops a program on
/// Escape (docs/adr/kernel-session-parents.md).
fn test_session_terminal_programs(guest: &mut Guest, model: &mut Desktop) -> Result<()> {
    guest.keys(&["f10", "down", "ret"])?;
    for key in [
        Key::Navigation(NavigationKey::Menu),
        Key::Navigation(NavigationKey::Down),
        Key::Byte(b'\r'),
    ] {
        model.launcher_key(key);
    }
    if model.window(2).application() != App::Terminal {
        return Err("the model did not open Terminal in window 3".into());
    }
    wait_after(
        guest,
        "Desktop: window 3 opened\r\n",
        1,
        "Desktop: window 3 frame ",
    )?;
    let session_spawn = |guest: &mut Guest, executable: &str| -> Result<String> {
        let marker = format!(" executable={executable} ");
        wait_for(guest, &marker)?;
        guest
            .trace()?
            .rsplit_once("Desktop: window 3 opened")
            .ok_or("missing Terminal window")?
            .1
            .lines()
            .filter_map(|line| line.strip_prefix("Task spawn: id=")?.split_once(&marker))
            .map(|(id, _)| id.to_owned())
            .next_back()
            .ok_or_else(|| format!("no spawn of executable {executable}").into())
    };
    type_line(guest, "hello")?;
    let hello = session_spawn(guest, "1")?;
    wait_for(
        guest,
        &format!("Task output: id={hello} bytes=37 waits=0 input=0\n"),
    )?;
    let trace = guest.trace()?;
    let after = trace
        .rsplit_once(&format!("Task spawn: id={hello} "))
        .map_or("", |(_, rest)| rest);
    if after.contains("Hello from a RAM") {
        return Err("the Terminal's hello printed to the serial console".into());
    }
    type_line(guest, "notes")?;
    let notes = session_spawn(guest, "3")?;
    guest.keys(&["esc"])?;
    wait_for(guest, &format!("Task cancel: id={notes}\n"))?;
    wait_for(guest, &format!("Task wait: id={notes} collected\n"))?;
    if guest.trace()?.contains("Desktop closed") {
        return Err("Escape closed the session instead of stopping the program".into());
    }
    println!("Desktop session: the Terminal ran hello in its window and Escape stopped a program.");
    Ok(())
}

/// The ordinary session starts with no window and no task button, and the
/// taskbar shows the UTC time the desktop reported.
fn test_session_start(
    guest: &mut Guest,
    disk: &Path,
    model: &mut Desktop,
    scale: i64,
) -> Result<()> {
    wait_for(guest, "Desktop: clock ")?;
    let trace = guest.trace()?;
    let session = trace
        .rsplit_once("Starting desktop.")
        .ok_or("missing desktop run")?
        .1;
    // The session's init spawns only the server, child id 2.
    if session.contains("Desktop: window 1 frame") || session.matches("Task spawn: ").count() != 1 {
        return Err("the session started a window before the user asked for one".into());
    }
    let reported = session
        .lines()
        .find_map(|line| line.strip_prefix("Desktop: clock "))
        .ok_or("missing clock report")?
        .trim_end()
        .to_owned();
    let empty = disk.with_extension("desktop-session-empty.ppm");
    settle(guest)?;
    capture(guest, &empty)?;
    let button = model.task_button(0);
    check(
        &empty,
        &[(
            (button.x as i64 + 2 * scale, button.y as i64 + 2 * scale),
            CONSOLE,
            "the taskbar without task buttons",
        )],
    )?;
    let clock = model.clock_bounds();
    let at = (
        clock.x as i64 + 3 * scale,
        clock.y as i64 + (clock.height as i64 - 7 * scale) / 2,
    );
    // The minute may turn between the report and the capture.
    let shown = |text: &str| check_gui_text(&empty, at, scale, text.as_bytes(), [0xff; 3], CONSOLE);
    if shown(&reported).is_err() {
        let (hours, minutes) = reported
            .split_once(' ')
            .and_then(|(time, _)| time.split_once(':'))
            .and_then(|(h, m)| Some((h.parse::<u8>().ok()?, m.parse::<u8>().ok()?)))
            .ok_or("malformed clock report")?;
        let next = (u16::from(hours) * 60 + u16::from(minutes) + 1) % (24 * 60);
        shown(&format!("{:02}:{:02} UTC", next / 60, next % 60))?;
    }
    Ok(())
}

fn check_sdk_text(path: &Path, start: (i64, i64), scale: i64, text: &[u8]) -> Result<()> {
    check_gui_text(
        path,
        start,
        scale,
        text,
        [0xee, 0xf3, 0xfa],
        [0x18, 0x23, 0x34],
    )
}

fn open_installed_apps(
    guest: &mut Guest,
    model: &mut Desktop,
    cursor: &mut (i64, i64),
    count: usize,
) -> Result<()> {
    let launcher = model.launcher_button();
    click_apps(guest, model, cursor, launcher)?;
    guest.prompt_text("Desktop: launcher opened\r\n", count)?;
    let installed = model.launcher_link(Target::BrowseInstalled);
    click_apps(guest, model, cursor, installed)?;
    guest.prompt_text("Desktop: installed apps page 1\r\n", count)?;
    Ok(())
}

fn click_apps(
    guest: &mut Guest,
    model: &mut Desktop,
    cursor: &mut (i64, i64),
    bounds: Rect,
) -> Result<()> {
    let (x, y) = center(bounds);
    click_at(guest, cursor, (x, y))?;
    let previous = model.cursor();
    model.pointer(Packet {
        dx: (x - previous.0 as i64) as i16,
        dy: (y - previous.1 as i64) as i16,
        buttons: LEFT,
        wheel: 0,
    });
    model.pointer(Packet {
        dx: 0,
        dy: 0,
        buttons: 0,
        wheel: 0,
    });
    Ok(())
}

fn click_at(guest: &mut Guest, cursor: &mut (i64, i64), target: (i64, i64)) -> Result<()> {
    move_to(guest, cursor, target)?;
    guest.send(b"mouse_button 1\nmouse_button 0\n")?;
    Ok(())
}

/// Wait until `text` appears after occurrence `count`, from one, of
/// `marker` in the trace.
fn wait_after(guest: &mut Guest, marker: &str, count: usize, text: &str) -> Result<()> {
    loop {
        let trace = guest.trace()?;
        if trace
            .match_indices(marker)
            .nth(count - 1)
            .is_some_and(|(index, _)| trace[index..].contains(text))
        {
            return Ok(());
        }
        if guest.child.try_wait()?.is_some() || std::time::Instant::now() >= guest.deadline {
            return Err(format!(
                "the desktop did not report {:?}. See {}",
                text.trim(),
                guest.log.display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Check the client frames in both captures. Each window shows its client's
/// surface at twice the size: the background, the first label column of C
/// and the typed text.
fn check_clients(clients: &Path, isolated: &Path, layout: &Layout) -> Result<()> {
    let scale = layout.title / 12;
    let body = |(x, y): (i64, i64), (sx, sy): (i64, i64)| {
        (x + scale + sx * scale, y + layout.title + sy * scale)
    };
    let (first, second) = (layout.first, layout.second);
    let notes_bottom = (layout.size.1 - layout.title) / scale - 2;
    // C lights its second column in its first row; h its first.
    let common = [
        (
            body(first, (90, 35)),
            CLIENT_BACKGROUNDS[0],
            "the first client's background",
        ),
        (
            body(first, (5, 4)),
            CLIENT_TEXT[0],
            "the first client's label",
        ),
        (
            body(second, (90, 35)),
            CLIENT_BACKGROUNDS[1],
            "the second client's background",
        ),
        // N lights the first column of its first row, and not the second.
        (body(second, (4, 4)), CLIENT_TEXT[1], "the notes label"),
        (
            body(second, (5, 4)),
            CLIENT_BACKGROUNDS[1],
            "the gap in the notes label",
        ),
        (
            body(second, (4, 16)),
            CLIENT_TEXT[1],
            "the second client's text",
        ),
        (
            body(second, (5, 16)),
            CLIENT_BACKGROUNDS[1],
            "the gap in the second client's text",
        ),
    ];
    check(clients, &common)?;
    check(isolated, &common)?;
    // Only the focused second client draws its bar at first.
    check(
        clients,
        &[
            (
                body(second, (50, notes_bottom)),
                CLIENT_TEXT[1],
                "the second client's focus bar",
            ),
            (
                body(first, (50, 39)),
                CLIENT_BACKGROUNDS[0],
                "the first client without focus",
            ),
            (
                body(second, (60, 35)),
                CLIENT_BACKGROUNDS[1],
                "the second client before the press",
            ),
        ],
    )?;
    check(
        isolated,
        &[
            // The x typed after the fault follows "hi" in the third cell.
            (
                body(second, (4 + 12, 18)),
                CLIENT_TEXT[1],
                "the text typed after the fault",
            ),
            // Enter moved the notes cursor to the second line, 10 rows
            // down: o lights the first column of its fourth row and k the
            // first column of its first row in the second cell.
            (
                body(second, (4, 26)),
                CLIENT_BACKGROUNDS[1],
                "the top of o on the second notes line",
            ),
            (
                body(second, (4, 29)),
                CLIENT_TEXT[1],
                "o on the second notes line",
            ),
            (
                body(second, (10, 26)),
                CLIENT_TEXT[1],
                "k on the second notes line",
            ),
            (
                body(second, (50, notes_bottom)),
                CLIENT_TEXT[1],
                "the second client's focus bar after the press",
            ),
            (
                body(second, (60, 35)),
                CLIENT_TEXT[1],
                "the mark of the press",
            ),
            (
                body(second, (59, 34)),
                CLIENT_TEXT[1],
                "the corner of the mark, clear of the cursor",
            ),
            (
                body(second, (62, 35)),
                CLIENT_BACKGROUNDS[1],
                "the edge of the mark",
            ),
            // The first client's last frame had the focus.
            (
                body(first, (50, 39)),
                CLIENT_TEXT[0],
                "the first client's last frame",
            ),
        ],
    )?;
    Ok(())
}

/// Milestone 092: the first client draws the moves and the release of the
/// drag it held: a line from pixel 10,30 to 40,30, 40,10 and 95,10, the
/// release clamped to the right edge, with squares on the press and release.
fn check_drag(dragged: &Path, layout: &Layout) -> Result<()> {
    let scale = layout.title / 12;
    let first = layout.first;
    let body = |(x, y): (i64, i64)| {
        (
            first.0 + scale + x * scale,
            first.1 + layout.title + y * scale,
        )
    };
    let (line, background) = (CLIENT_TEXT[0], CLIENT_BACKGROUNDS[0]);
    check(
        dragged,
        &[
            (body((25, 30)), line, "the first leg of the drag"),
            (body((40, 20)), line, "the second leg of the drag"),
            (body((70, 10)), line, "the drag past the surface edge"),
            (body((95, 9)), line, "the release square at the edge"),
            (body((94, 11)), line, "the release square below the line"),
            (body((9, 29)), line, "the press square"),
            (body((25, 20)), background, "the surface away from the drag"),
            (body((41, 20)), background, "the side of the second leg"),
            (body((92, 9)), background, "the side of the release square"),
            (body((50, 39)), line, "the first client's focus bar"),
        ],
    )
}

/// Wait until `text` appears after the latest start of the desktop program.
fn wait_for(guest: &mut Guest, text: &str) -> Result<()> {
    loop {
        let trace = guest.trace()?;
        let latest = trace
            .rsplit_once("Starting desktop.")
            .map_or("", |(_, rest)| rest);
        if latest.contains(text) {
            return Ok(());
        }
        if guest.child.try_wait()?.is_some() || std::time::Instant::now() >= guest.deadline {
            return Err(format!(
                "the desktop did not report {:?}. See {}",
                text.trim_end(),
                guest.log.display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Milestone 088: check the last paint summary in `trace`. Off-screen
/// composition writes every damaged framebuffer pixel exactly once.
fn check_painted(trace: &str) -> Result<()> {
    let summary = trace
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("Desktop painted: "))
        .ok_or("the desktop did not report its painting")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [repaints, damaged, written] = numbers[..] else {
        return Err(format!("unexpected paint summary {summary:?}").into());
    };
    if repaints == 0 || damaged == 0 {
        return Err(format!("the desktop painted nothing: {summary:?}").into());
    }
    if written != damaged {
        return Err(format!(
            "the desktop wrote {written} framebuffer pixels for {damaged} damaged pixels"
        )
        .into());
    }
    Ok(())
}

/// Wait until the desktop has reported no new frame for half a second, so
/// the clients have drawn every event sent to them.
fn settle(guest: &mut Guest) -> Result<()> {
    let frames = |trace: &str| trace.matches(" frame ").count();
    let mut seen = frames(&guest.trace()?);
    let mut quiet = std::time::Instant::now();
    loop {
        thread::sleep(Duration::from_millis(50));
        let count = frames(&guest.trace()?);
        if count != seen {
            seen = count;
            quiet = std::time::Instant::now();
        } else if quiet.elapsed() >= Duration::from_millis(500) {
            return Ok(());
        }
        if guest.child.try_wait()?.is_some() || std::time::Instant::now() >= guest.deadline {
            return Err(format!("the desktop did not settle. See {}", guest.log.display()).into());
        }
    }
}

/// Type a line with the PS/2 keyboard and press Enter.
fn type_line(guest: &mut Guest, text: &str) -> Result<()> {
    let mut keys: Vec<String> = text
        .chars()
        .map(|character| match character {
            ' ' => "spc".to_owned(),
            '-' => "minus".to_owned(),
            '.' => "dot".to_owned(),
            '/' => "slash".to_owned(),
            other => other.to_string(),
        })
        .collect();
    keys.push("ret".to_owned());
    guest.keys(&keys.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Move the cursor in steps small enough for one PS/2 packet each.
fn move_to(guest: &mut Guest, cursor: &mut (i64, i64), target: (i64, i64)) -> Result<()> {
    while *cursor != target {
        let dx = (target.0 - cursor.0).clamp(-60, 60);
        let dy = (target.1 - cursor.1).clamp(-60, 60);
        guest.send(format!("mouse_move {dx} {dy}\n").as_bytes())?;
        cursor.0 += dx;
        cursor.1 += dy;
        thread::sleep(Duration::from_millis(60));
    }
    Ok(())
}

/// Wait for a report and record it in the expected sequence.
fn expect(guest: &mut Guest, reports: &mut Vec<String>, line: &str) -> Result<()> {
    reports.push(line.to_owned());
    guest.prompt_text(line, 1).map(drop).map_err(|_| {
        format!(
            "the desktop did not report {:?}. See {}",
            line.trim_end(),
            guest.log.display()
        )
        .into()
    })
}

/// Capture the screen and wait until QEMU has written the whole image.
fn capture(guest: &mut Guest, path: &Path) -> Result<()> {
    guest.capture(path)?;
    for _ in 0..200 {
        if release::read_screen(path).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(format!("QEMU did not write {}", path.display()).into())
}

/// Require every pixel in `[left, right) x [top, bottom)` to have `color`.
fn check_region(
    path: &Path,
    (left, top, right, bottom): (i64, i64, i64, i64),
    color: [u8; 3],
    what: &str,
) -> Result<()> {
    let (width, _, pixels) = release::read_screen(path)?;
    for y in top..bottom {
        for x in left..right {
            let pixel = release::screen_pixel(width, &pixels, x as usize, y as usize);
            if pixel != color {
                return Err(format!(
                    "{what} at {x},{y} is {pixel:02x?}, expected {color:02x?}. See {}",
                    path.display()
                )
                .into());
            }
        }
    }
    Ok(())
}

fn check(path: &Path, expected: &[((i64, i64), [u8; 3], &str)]) -> Result<()> {
    let (width, _, pixels) = release::read_screen(path)?;
    for &((x, y), color, what) in expected {
        let pixel = release::screen_pixel(width, &pixels, x as usize, y as usize);
        if pixel != color {
            return Err(format!(
                "{what} at {x},{y} is {pixel:02x?}, expected {color:02x?}. See {}",
                path.display()
            )
            .into());
        }
    }
    Ok(())
}
