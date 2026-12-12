//! The ordinary desktop session: an empty workspace, a packed taskbar and
//! the UTC clock.

use nova_abi::{
    desktop::{self, App, Desktop, Event, Rect, Target, Visibility, WINDOWS, WindowAction},
    keyboard::{Key, NavigationKey},
    paint::Canvas,
    pointer::{LEFT, Packet},
};

fn session() -> Desktop {
    let mut desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    desktop.enable_notes();
    desktop.enable_terminal();
    desktop.enable_files();
    desktop.start_session();
    desktop
}

fn click(desktop: &mut Desktop, bounds: Rect) -> Option<Event> {
    assert!(!bounds.is_empty());
    let (x, y) = desktop.cursor();
    let dx = (bounds.x + bounds.width / 2) as i16 - x as i16;
    let dy = (bounds.y + bounds.height / 2) as i16 - y as i16;
    desktop.pointer(Packet {
        dx,
        dy,
        buttons: LEFT,
        wheel: 0,
    });
    desktop
        .pointer(Packet {
            dx: 0,
            dy: 0,
            buttons: 0,
            wheel: 0,
        })
        .event
}

fn launch(desktop: &mut Desktop, app: App) -> usize {
    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    match click(desktop, desktop.launcher_item(app)) {
        Some(Event::Window {
            window,
            action: WindowAction::Opened,
        }) => window,
        other => panic!("{app:?} did not open: {other:?}"),
    }
}

struct Pixels {
    width: usize,
    pixels: Vec<u32>,
}

impl Canvas for Pixels {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, color: u32) {
        for row in y..y + height {
            for column in x..x + width {
                if let Some(pixel) = self.pixels.get_mut(row * self.width + column)
                    && column < self.width
                {
                    *pixel = color;
                }
            }
        }
    }
}

#[test]
fn a_session_starts_empty_and_offers_only_real_applications() {
    let mut desktop = session();
    assert!(desktop.is_session());
    assert_eq!(desktop.focus(), None);
    assert_eq!(desktop.order().count(), 0);
    for index in 0..WINDOWS {
        assert_eq!(desktop.window(index).visibility(), Visibility::Closed);
    }
    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    assert!(desktop.launcher_item(App::Demo).is_empty());
    for app in [App::Notes, App::Terminal, App::Files] {
        assert!(!desktop.launcher_item(app).is_empty(), "{app:?}");
    }
    // The keyboard selection starts on the first real application.
    let update = desktop.launcher_key(Key::Byte(b'\r'));
    assert_eq!(
        update.event,
        Some(Event::Window {
            window: 0,
            action: WindowAction::Opened
        })
    );
    assert_eq!(desktop.window(0).application(), App::Notes);
}

#[test]
fn taskbar_buttons_pack_and_follow_open_windows() {
    let mut desktop = session();
    let notes = launch(&mut desktop, App::Notes);
    let terminal = launch(&mut desktop, App::Terminal);
    let files = launch(&mut desktop, App::Files);
    assert_eq!((notes, terminal, files), (0, 1, 2));
    let first = desktop.task_button(0);
    let launcher = desktop.launcher_button();
    assert!(first.x > launcher.x + launcher.width);
    assert!(desktop.task_button(2).x + desktop.task_button(2).width <= desktop.clock_bounds().x);

    // Closing the first window moves the others left.
    let close = desktop.control(0, nova_abi::desktop::Control::Close);
    assert_eq!(
        click(&mut desktop, close),
        Some(Event::Window {
            window: 0,
            action: WindowAction::Closed
        })
    );
    assert_eq!(desktop.task_button(1).x, first.x);
    assert_eq!(
        desktop.hit(first.x + 1, first.y + 1),
        Target::Taskbar(1),
        "the Terminal button moved into the first position"
    );
    // A closed window has no button to reopen in a session.
    let terminal_button = desktop.task_button(1);
    assert!(click(&mut desktop, terminal_button).is_some());
    assert_eq!(desktop.focus(), Some(1));
}

#[test]
fn the_clock_shows_valid_utc_time_and_repaints_only_on_change() {
    let mut desktop = session();
    assert_eq!(desktop.clock_text(), None);
    let bounds = desktop.clock_bounds();
    assert!(bounds.x + bounds.width <= desktop.settings_button().x);
    assert!(desktop.taskbar().contains(bounds.x, bounds.y));
    assert_eq!(desktop.set_clock(Some((9, 41))), bounds);
    assert_eq!(&desktop.clock_text().unwrap(), b"09:41 UTC");
    assert!(desktop.set_clock(Some((9, 41))).is_empty());
    assert_eq!(desktop.set_clock(Some((23, 5))), bounds);
    assert_eq!(&desktop.clock_text().unwrap(), b"23:05 UTC");
    // Invalid readings hide the clock instead of drawing nonsense.
    assert_eq!(desktop.set_clock(Some((24, 0))), bounds);
    assert_eq!(desktop.clock_text(), None);

    desktop.set_clock(Some((12, 30)));
    let (width, height) = (1280, 800);
    let mut screen = Pixels {
        width,
        pixels: vec![0; width * height],
    };
    desktop::render(&mut screen, &desktop, Rect::new(0, 0, width, height), 2);
    let white = (bounds.y..bounds.y + bounds.height)
        .flat_map(|y| (bounds.x..bounds.x + bounds.width).map(move |x| (x, y)))
        .filter(|&(x, y)| screen.pixels[y * width + x] == desktop::colors::CURSOR)
        .count();
    assert!(
        white > 50,
        "the clock digits were not drawn ({white} pixels)"
    );
}

#[test]
fn the_prototype_layout_keeps_its_pinned_windows() {
    let mut desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    desktop.enable_notes();
    assert!(!desktop.is_session());
    assert_eq!(desktop.order().count(), 2);
    let pinned = desktop.task_button(1);
    let close = desktop.control(0, nova_abi::desktop::Control::Close);
    click(&mut desktop, close);
    // Closed pinned windows keep their buttons in place.
    assert_eq!(desktop.task_button(1), pinned);
    let first = desktop.task_button(0);
    assert_eq!(desktop.hit(first.x + 1, first.y + 1), Target::Taskbar(0));
}

#[test]
fn a_session_exits_from_the_launcher_instead_of_escape() {
    let mut desktop = session();
    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    let exit = desktop.launcher_link(Target::ExitDesktop);
    assert!(!exit.is_empty());
    let files = desktop.launcher_item(App::Files);
    assert!(exit.y > files.y, "Exit follows the applications");
    // End selects it from the keyboard and Enter leaves the session.
    desktop.launcher_key(Key::Navigation(NavigationKey::End));
    let update = desktop.launcher_key(Key::Byte(b'\r'));
    assert_eq!(update.event, Some(Event::ExitDesktop));
    assert!(!desktop.launcher_open());

    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    assert_eq!(click(&mut desktop, exit), Some(Event::ExitDesktop));

    let mut prototype = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    prototype.launcher_key(Key::Navigation(NavigationKey::Menu));
    assert!(prototype.launcher_link(Target::ExitDesktop).is_empty());
}

#[test]
fn a_full_session_launcher_keeps_exit_above_the_capacity_message() {
    let mut desktop = session();
    for app in [App::Notes, App::Terminal, App::Files]
        .into_iter()
        .cycle()
        .take(WINDOWS)
    {
        launch(&mut desktop, app);
    }
    assert!(desktop.order().count() == WINDOWS);
    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    let exit = desktop.launcher_link(Target::ExitDesktop);
    assert!(!exit.is_empty());
    desktop.launcher_key(Key::Navigation(NavigationKey::Home));
    let update = desktop.launcher_key(Key::Byte(b'\r'));
    assert_eq!(
        update.event,
        Some(Event::ExitDesktop),
        "with no free window, Exit is the only keyboard target"
    );
}
