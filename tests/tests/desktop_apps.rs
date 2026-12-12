use nova_abi::{
    desktop::{App, Desktop, Event, Geometry, Rect, Target, WINDOWS, WindowAction},
    desktop_apps::{InstalledApps, PackageName},
    keyboard::{Key, NavigationKey},
    pointer::{LEFT, Packet},
    storage::vfs_packages::PACKAGE_LIMIT,
};

#[test]
fn installed_rows_are_sorted_and_keep_only_valid_unique_names() {
    let apps = InstalledApps::decode(b"zed 2.0.1\nalpha 1.0.0\n").unwrap();
    assert_eq!(
        apps.names()
            .iter()
            .map(PackageName::text)
            .collect::<Vec<_>>(),
        ["alpha", "zed"]
    );
    assert!(InstalledApps::decode(b"").unwrap().names().is_empty());
    for invalid in [
        b"sample 1.0.0".as_slice(),
        b"../sample 1.0.0\n",
        b"sample 01.0.0\n",
        b"sample 1.0.0\nsample 1.0.1\n",
        b"sample 1.0.0\n\0",
    ] {
        assert!(InstalledApps::decode(invalid).is_none(), "{invalid:?}");
    }
    assert!(InstalledApps::decode(registry(PACKAGE_LIMIT + 1).as_bytes()).is_none());
}

fn registry(count: usize) -> String {
    (0..count).map(|i| format!("app-{i:02} 1.0.0\n")).collect()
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

#[test]
fn a_small_launcher_reaches_every_installed_app_and_obeys_the_window_limit() {
    let mut desktop = Desktop::new(Geometry {
        width: 240,
        height: 115,
        title: 12,
        cursor: (8, 12),
    })
    .unwrap();
    assert!(desktop.launcher_link(Target::BrowseInstalled).is_empty());
    desktop.enable_notes();
    desktop.enable_terminal();
    desktop.enable_files();
    let apps = InstalledApps::decode(registry(PACKAGE_LIMIT).as_bytes()).unwrap();
    let all = apps.names().to_vec();
    desktop.set_installed_apps(apps);
    let launcher = desktop.launcher_button();
    let installed = desktop.launcher_link(Target::BrowseInstalled);
    click(&mut desktop, launcher);
    assert_eq!(
        click(&mut desktop, installed),
        Some(Event::InstalledApps { page: Some(0) })
    );
    let mut reached = Vec::new();
    let mut page = 0;
    loop {
        for (index, &name) in all.iter().enumerate() {
            let app = App::Installed(index as u8);
            let bounds = desktop.launcher_item(app);
            if !bounds.is_empty() {
                assert_eq!(desktop.hit(bounds.x, bounds.y), Target::Launch(app));
                reached.push(name);
            }
        }
        let more = desktop.launcher_link(Target::LauncherMore);
        page += 1;
        let event = click(&mut desktop, more);
        if event == Some(Event::InstalledApps { page: Some(0) }) {
            break;
        }
        assert_eq!(event, Some(Event::InstalledApps { page: Some(page) }));
        assert!(page < PACKAGE_LIMIT);
    }
    assert!(page > 1);
    assert_eq!(reached, all);
    let back = desktop.launcher_link(Target::LauncherBack);
    assert_eq!(
        click(&mut desktop, back),
        Some(Event::InstalledApps { page: None })
    );
    assert!(!desktop.launcher_item(App::Files).is_empty());
    click(&mut desktop, installed);
    let application = App::Installed(0);
    let row = desktop.launcher_item(application);
    assert_eq!(
        click(&mut desktop, row),
        Some(Event::Window {
            window: 2,
            action: WindowAction::Opened
        })
    );
    assert_eq!(desktop.window(2).application(), application);
    fill_windows(&mut desktop, 3);
    click(&mut desktop, launcher);
    let installed = desktop.launcher_link(Target::BrowseInstalled);
    click(&mut desktop, installed);
    let another = desktop.launcher_item(App::Installed(1));
    assert!(!matches!(
        click(&mut desktop, another),
        Some(Event::Window { .. })
    ));
    assert_eq!(desktop.window(2).application(), application);
}

/// Open installed app 1 in every window from `first` up, through the
/// pointer launcher.
fn fill_windows(desktop: &mut Desktop, first: usize) {
    for window in first..WINDOWS {
        if !desktop.launcher_open() {
            let launcher = desktop.launcher_button();
            click(desktop, launcher);
        }
        let installed = desktop.launcher_link(Target::BrowseInstalled);
        if !installed.is_empty() {
            click(desktop, installed);
        }
        let mut app = desktop.launcher_item(App::Installed(1));
        while app.is_empty() {
            let more = desktop.launcher_link(Target::LauncherMore);
            click(desktop, more);
            app = desktop.launcher_item(App::Installed(1));
        }
        assert_eq!(
            click(desktop, app),
            Some(Event::Window {
                window,
                action: WindowAction::Opened
            })
        );
    }
}

#[test]
fn keyboard_launch_reaches_later_pages_and_keeps_full_menu_navigation_enabled() {
    use NavigationKey::{Down, End, Home, Menu, Up};
    let mut desktop = Desktop::new(Geometry {
        width: 240,
        height: 115,
        title: 12,
        cursor: (8, 12),
    })
    .unwrap();
    desktop.set_installed_apps(InstalledApps::decode(registry(10).as_bytes()).unwrap());
    let enter = Key::Byte(b'\r');
    assert_eq!(
        desktop.launcher_key(Key::Navigation(Menu)).event,
        Some(Event::Launcher { open: true })
    );
    desktop.launcher_key(Key::Navigation(Up));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::InstalledApps { page: Some(0) })
    );
    desktop.launcher_key(Key::Navigation(Home));
    desktop.launcher_key(Key::Navigation(Down));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::InstalledApps { page: Some(1) })
    );
    let next = (0..10)
        .map(App::Installed)
        .find(|&app| !desktop.launcher_item(app).is_empty())
        .unwrap();
    assert_ne!(next, App::Installed(0));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::Window {
            window: 2,
            action: WindowAction::Opened
        })
    );
    assert_eq!(desktop.window(2).application(), next);
    assert_eq!(desktop.focus(), Some(2));
    fill_windows(&mut desktop, 3);
    if desktop.launcher_open() {
        desktop.launcher_key(Key::Navigation(Menu));
    }

    desktop.launcher_key(Key::Navigation(Menu));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::InstalledApps { page: Some(0) })
    );
    desktop.launcher_key(Key::Navigation(End));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::InstalledApps { page: Some(1) })
    );
    desktop.launcher_key(Key::Navigation(Home));
    assert_eq!(
        desktop.launcher_key(enter).event,
        Some(Event::InstalledApps { page: None })
    );
    assert!(desktop.launcher_open());
    assert_eq!(desktop.window(2).application(), next);
    assert_eq!(
        desktop.launcher_key(Key::Navigation(Menu)).event,
        Some(Event::Launcher { open: false })
    );
}

#[test]
fn pointer_motion_cancels_keyboard_selection_without_activating_a_row() {
    let mut desktop = Desktop::new(Geometry {
        width: 800,
        height: 600,
        title: 12,
        cursor: (8, 12),
    })
    .unwrap();
    let enter = Key::Byte(b'\r');
    desktop.launcher_key(Key::Navigation(NavigationKey::Menu));
    let row = desktop.launcher_item(App::Demo);
    let update = desktop.pointer(Packet {
        dx: 1,
        dy: 0,
        buttons: 0,
        wheel: 0,
    });
    assert_eq!(update.damage.intersect(row), row);
    assert_eq!(desktop.launcher_key(enter).event, None);
    assert_eq!(desktop.focus(), Some(1));
    assert!(desktop.launcher_open());
    assert_eq!(
        click(&mut desktop, row),
        Some(Event::Window {
            window: 2,
            action: WindowAction::Opened,
        })
    );
}
