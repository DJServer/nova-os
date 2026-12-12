use nova_abi::{
    desktop::{
        self, App, Control, Desktop, Event, Geometry, Rect, TEXT, Target, ThemeStatus, Visibility,
        WINDOWS, WindowAction, WindowMenuItem,
    },
    desktop_settings::Theme,
    keyboard::{Key, NavigationKey},
    pointer::{LEFT, Packet, PacketDecoder, RIGHT},
    surface::{Extent, WindowOptions},
};

fn decode(bytes: &[u8]) -> (Vec<Packet>, u32) {
    let mut decoder = PacketDecoder::default();
    let packets = bytes
        .iter()
        .filter_map(|&byte| decoder.push(byte))
        .collect();
    (packets, decoder.dropped())
}

#[test]
fn packets_decode_signed_screen_movement_and_buttons() {
    let (packets, dropped) = decode(&[
        0x08, 5, 3, // right and up
        0x39, 0xfb, 0xfd, // left, down, left button
        0x0a, 0, 0, // right button only
        0x28, 0, 0x81, // the largest downward step without overflow
    ]);
    assert_eq!(dropped, 0);
    assert_eq!(
        packets,
        [
            Packet {
                dx: 5,
                dy: -3,
                buttons: 0,
                wheel: 0
            },
            Packet {
                dx: -5,
                dy: 3,
                buttons: LEFT,
                wheel: 0
            },
            Packet {
                dx: 0,
                dy: 0,
                buttons: RIGHT,
                wheel: 0
            },
            Packet {
                dx: 0,
                dy: 127,
                buttons: 0,
                wheel: 0
            },
        ]
    );
}

#[test]
fn decoder_resynchronizes_and_drops_overflow() {
    // Two stray movement bytes lack the synchronization bit; the overflow
    // packet is consumed whole and discarded.
    let (packets, dropped) = decode(&[0x05, 0x03, 0x48, 0xff, 0xff, 0x09, 1, 1]);
    assert_eq!(dropped, 3);
    assert_eq!(
        packets,
        [Packet {
            dx: 1,
            dy: -1,
            buttons: LEFT,
            wheel: 0
        }]
    );

    let mut decoder = PacketDecoder::default();
    assert_eq!(decoder.push(0x08), None);
    decoder.reset();
    assert_eq!(decoder.push(0x09), None);
    assert_eq!(decoder.push(2), None);
    assert_eq!(
        decoder.push(0),
        Some(Packet {
            dx: 2,
            dy: 0,
            buttons: LEFT,
            wheel: 0
        })
    );
}

fn desktop() -> Desktop {
    Desktop::new(Geometry {
        width: 800,
        height: 600,
        title: 24,
        cursor: (16, 24),
    })
    .unwrap()
}

fn step(dx: i16, dy: i16, buttons: u8) -> Packet {
    Packet {
        dx,
        dy,
        buttons,
        wheel: 0,
    }
}

#[test]
fn layout_overlaps_two_windows_with_the_second_in_front() {
    let desktop = desktop();
    assert_eq!(desktop.window(0).frame, Rect::new(80, 100, 300, 225));
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 300, 225));
    assert_eq!(desktop.order().collect::<Vec<_>>(), [0, 1]);
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(desktop.cursor(), (400, 300));
    // The overlap belongs to the front window.
    assert_eq!(desktop.hit(330, 190), Target::Title(1));
    assert_eq!(desktop.hit(330, 250), Target::Body(1));
    assert_eq!(desktop.hit(100, 110), Target::Title(0));
    assert_eq!(desktop.hit(10, 10), Target::Desktop);
    assert!(
        Desktop::new(Geometry {
            width: 64,
            height: 48,
            title: 24,
            cursor: (16, 24),
        })
        .is_none()
    );
}

#[test]
fn cursor_stays_on_screen_and_reports_its_damage() {
    let mut desktop = desktop();
    let update = desktop.pointer(step(10, -20, 0));
    assert_eq!(desktop.cursor(), (410, 280));
    assert_eq!(update.damage, Rect::new(400, 280, 26, 44));
    assert_eq!(update.event, None);
    for _ in 0..10 {
        desktop.pointer(step(-127, 127, 0));
    }
    assert_eq!(desktop.cursor(), (0, 599));
    for _ in 0..10 {
        desktop.pointer(step(127, -127, 0));
    }
    assert_eq!(desktop.cursor(), (799, 0));
}

#[test]
fn title_drag_moves_the_window_and_keeps_its_title_on_screen() {
    let mut desktop = desktop();
    // Move onto the second window's title bar and press.
    desktop.pointer(step(-50, -110, 0));
    let press = desktop.pointer(step(0, 0, LEFT));
    assert_eq!(
        press.event,
        Some(Event::Press {
            x: 350,
            y: 190,
            target: Target::Title(1)
        })
    );
    let drag = desktop.pointer(step(100, 50, LEFT));
    assert_eq!(desktop.window(1).frame, Rect::new(420, 230, 300, 225));
    assert_eq!(drag.damage, Rect::new(320, 180, 400, 275));
    let release = desktop.pointer(step(0, 0, 0));
    assert_eq!(
        release.event,
        Some(Event::Release {
            x: 450,
            y: 240,
            moved: Some((1, 420, 230))
        })
    );
    // Moving without the button does not drag.
    desktop.pointer(step(-30, 0, 0));
    assert_eq!(desktop.window(1).frame.x, 420);

    // Drag far past the corner: the window stops at the screen edge.
    desktop.pointer(step(0, 0, LEFT));
    for _ in 0..10 {
        desktop.pointer(step(127, 127, LEFT));
    }
    assert_eq!(desktop.window(1).frame, Rect::new(500, 552, 300, 225));
    desktop.pointer(step(0, 0, 0));
}

#[test]
fn resize_grip_keeps_the_window_anchored_and_limits_its_size() {
    let mut desktop = desktop();
    // The front window's body covers the back window's grip.
    assert_eq!(desktop.hit(376, 320), Target::Body(1));

    desktop.pointer(step(216, 101, 0));
    assert_eq!(desktop.hit(616, 401), Target::Resize(1));
    assert_eq!(
        desktop.pointer(step(0, 0, LEFT)).event,
        Some(Event::Press {
            x: 616,
            y: 401,
            target: Target::Resize(1)
        })
    );
    let shrink = desktop.pointer(step(-124, -117, LEFT));
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 176, 108));
    assert!(shrink.damage.contains(619, 404));
    assert!(shrink.damage.contains(495, 287));

    // Include the final packet's motion, and stop changing size after release.
    assert_eq!(
        desktop.pointer(step(-124, -117, 0)).event,
        Some(Event::Resized {
            window: 1,
            width: 52,
            height: 48
        })
    );
    desktop.pointer(step(0, 56, 0));
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 52, 48));
    assert_eq!(desktop.hit(368, 195), Target::Control(1, Control::Close));
    assert_eq!(desktop.hit(368, 223), Target::Resize(1));
    desktop.pointer(step(0, 0, LEFT));
    for _ in 0..5 {
        desktop.pointer(step(127, 127, LEFT));
    }
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 480, 396));
    assert_eq!(desktop.focus(), Some(1));
}

#[test]
fn resizing_an_exposed_grip_raises_the_back_window() {
    let mut desktop = desktop();
    desktop.pointer(step(-70, 20, 0));
    // Move to the part of window 1's corner made accessible after moving window 2.
    desktop.pointer(step(0, -130, 0));
    desktop.pointer(step(0, 0, LEFT));
    desktop.pointer(step(127, 0, LEFT));
    desktop.pointer(step(0, 0, 0));
    desktop.pointer(step(-81, 130, 0));
    let press = desktop.pointer(step(0, 0, LEFT));
    assert_eq!(
        press.event,
        Some(Event::Press {
            x: 376,
            y: 320,
            target: Target::Resize(0)
        })
    );
    assert_eq!(desktop.order().collect::<Vec<_>>(), [1, 0]);
    desktop.pointer(step(32, 24, 0));
    assert_eq!(desktop.window(0).frame, Rect::new(80, 100, 332, 249));
}

#[test]
fn press_raises_and_focuses_and_keys_reach_the_focused_window() {
    let mut desktop = desktop();
    assert!(desktop.key(b'a').damage == desktop.window(1).frame);
    // Press the first window's body where the second does not cover it.
    desktop.pointer(step(-300, -100, 0));
    let press = desktop.pointer(step(0, 0, LEFT));
    assert_eq!(
        press.event,
        Some(Event::Press {
            x: 100,
            y: 200,
            target: Target::Body(0)
        })
    );
    assert_eq!(desktop.order().collect::<Vec<_>>(), [1, 0]);
    assert_eq!(desktop.focus(), Some(0));
    assert!(press.damage.contains(80, 100));
    assert!(press.damage.contains(619, 180));
    assert!(press.damage.contains(4, 580));
    // A body press does not start a drag.
    desktop.pointer(step(40, 0, LEFT));
    assert_eq!(desktop.window(0).frame.x, 80);
    desktop.pointer(step(0, 0, 0));
    // The overlap now belongs to the first window.
    assert_eq!(desktop.hit(330, 190), Target::Body(0));

    for &byte in b"hi\x08!\x1b" {
        desktop.key(byte);
    }
    assert_eq!(desktop.window(0).text(), b"h!");
    assert_eq!(desktop.window(1).text(), b"a");
    assert!(desktop.key(0x1b).damage.is_empty());
    for _ in 0..TEXT + 3 {
        desktop.key(b'x');
    }
    assert_eq!(desktop.window(0).text().len(), TEXT);

    // A press on the desktop changes nothing.
    desktop.pointer(step(0, 0, 0));
    desktop.pointer(step(-127, -127, 0));
    desktop.pointer(step(-13, -73, 0));
    let press = desktop.pointer(step(0, 0, LEFT));
    assert_eq!(
        press.event,
        Some(Event::Press {
            x: 0,
            y: 0,
            target: Target::Desktop
        })
    );
    assert_eq!(desktop.focus(), Some(0));
}

#[test]
fn window_buttons_preserve_state_on_minimize_and_reset_it_on_reopen() {
    let mut desktop = desktop();
    let frame = desktop.window(1).frame;
    let minimize = desktop.control(1, Control::Minimize);
    let maximize = desktop.control(1, Control::Maximize);
    let close = desktop.control(1, Control::Close);
    let task = desktop.task_button(1);

    desktop.key(b'a');
    assert_action(&mut desktop, minimize, WindowAction::Minimized);
    assert_eq!(desktop.focus(), Some(0));
    assert_eq!(desktop.window(1).visibility(), Visibility::Minimized);
    assert_eq!(desktop.hit(590, 230), Target::Desktop);
    desktop.key(b'b');
    assert_eq!(desktop.window(0).text(), b"b");

    assert_action(&mut desktop, task, WindowAction::Restored);
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(desktop.window(1).frame, frame);
    assert_eq!(desktop.window(1).text(), b"a");
    assert_action(&mut desktop, maximize, WindowAction::Maximized);
    let full = Rect::new(0, 0, 800, desktop.taskbar().y);
    assert_eq!(desktop.window(1).frame, full);
    assert_eq!(desktop.hit(798, full.height - 1), Target::Body(1));

    let max_minimize = desktop.control(1, Control::Minimize);
    assert_action(&mut desktop, max_minimize, WindowAction::Minimized);
    assert_action(&mut desktop, task, WindowAction::Restored);
    assert_eq!(desktop.window(1).frame, full);
    let restore = desktop.control(1, Control::Maximize);
    assert_action(&mut desktop, restore, WindowAction::Restored);
    assert_eq!(desktop.window(1).frame, frame);

    assert_action(&mut desktop, close, WindowAction::Closed);
    let first_minimize = desktop.control(0, Control::Minimize);
    click(&mut desktop, first_minimize);
    assert_eq!(desktop.focus(), None);
    assert!(desktop.key(b'c').damage.is_empty());
    assert_action(&mut desktop, task, WindowAction::Opened);
    assert_eq!(desktop.window(1).text(), b"");
    assert_eq!(desktop.window(1).frame, frame);
}

#[test]
fn keyboard_cycles_live_slots_in_both_directions_and_restores_minimized_windows() {
    use NavigationKey::{CloseWindow, NextWindow, PreviousWindow};
    let mut desktop = desktop();
    let action = |desktop: &mut Desktop, key, window, action| {
        assert_eq!(
            desktop.window_shortcut(key).event,
            Some(Event::Window { window, action })
        );
    };
    desktop.key(b'n');
    let minimize = desktop.control(1, Control::Minimize);
    assert_action(&mut desktop, minimize, WindowAction::Minimized);
    action(&mut desktop, NextWindow, 1, WindowAction::Restored);
    assert_eq!(desktop.window(1).text(), b"n");

    let launcher = desktop.launcher_button();
    click(&mut desktop, launcher);
    let demo = desktop.launcher_item(App::Demo);
    click(&mut desktop, demo);
    assert_eq!(desktop.focus(), Some(2));
    action(&mut desktop, NextWindow, 0, WindowAction::Activated);
    action(&mut desktop, PreviousWindow, 2, WindowAction::Activated);
    action(&mut desktop, NextWindow, 0, WindowAction::Activated);
    action(&mut desktop, CloseWindow, 0, WindowAction::Closed);
    assert_eq!(desktop.focus(), Some(2));
    action(&mut desktop, NextWindow, 1, WindowAction::Activated);
    action(&mut desktop, PreviousWindow, 2, WindowAction::Activated);
    assert_eq!(desktop.window(0).visibility(), Visibility::Closed);

    action(&mut desktop, CloseWindow, 2, WindowAction::Closed);
    assert_eq!(desktop.window_shortcut(NextWindow).event, None);
    assert_action(&mut desktop, minimize, WindowAction::Minimized);
    assert_eq!(desktop.focus(), None);
    action(&mut desktop, PreviousWindow, 1, WindowAction::Restored);
}

#[test]
fn window_shortcuts_share_close_requests_and_wait_for_modal_input_to_finish() {
    use NavigationKey::{CloseWindow, Menu, NextWindow};
    let mut desktop = desktop();
    desktop.enable_graceful_close(1);
    desktop.launcher_key(Key::Navigation(Menu));
    assert_eq!(desktop.window_shortcut(CloseWindow).event, None);
    assert_eq!(desktop.window_shortcut(NextWindow).event, None);
    assert!(desktop.launcher_open());
    desktop.dismiss_launcher();

    let frame = desktop.window(1).frame;
    aim(&mut desktop, Rect::new(frame.x + 20, frame.y + 2, 1, 1));
    desktop.pointer(step(0, 0, LEFT));
    assert_eq!(desktop.window_shortcut(CloseWindow).event, None);
    desktop.pointer(step(0, 0, 0));
    assert_eq!(
        desktop.window_shortcut(CloseWindow).event,
        Some(Event::Window {
            window: 1,
            action: WindowAction::Closing
        })
    );
    assert!(desktop.closing(1));
    assert_eq!(
        desktop.window_shortcut(CloseWindow).event,
        Some(Event::Window {
            window: 1,
            action: WindowAction::Closed
        })
    );
    assert_eq!(desktop.focus(), Some(0));
}

fn right_click(desktop: &mut Desktop, bounds: Rect) -> Option<Event> {
    aim(desktop, bounds);
    let event = desktop.pointer(step(0, 0, RIGHT)).event;
    desktop.pointer(step(0, 0, 0));
    event
}

#[test]
fn a_minimized_window_can_close_from_the_taskbar_menu() {
    let mut desktop = desktop();
    desktop.enable_graceful_close(1);
    let task = desktop.task_button(1);
    let minimize = desktop.control(1, Control::Minimize);
    assert_action(&mut desktop, minimize, WindowAction::Minimized);
    assert_eq!(
        right_click(&mut desktop, task),
        Some(Event::WindowMenu {
            window: 1,
            open: true
        })
    );
    assert_eq!(desktop.focus(), Some(0));
    assert!(
        desktop
            .window_menu_item(WindowMenuItem::Minimize)
            .is_empty()
    );
    assert!(!desktop.window_menu_item(WindowMenuItem::Restore).is_empty());
    let close = desktop.window_menu_item(WindowMenuItem::Close);
    assert_action(&mut desktop, close, WindowAction::Closing);
    assert_eq!(desktop.window(1).visibility(), Visibility::Minimized);

    right_click(&mut desktop, task);
    let close = desktop.window_menu_item(WindowMenuItem::Close);
    assert_action(&mut desktop, close, WindowAction::Closed);
    assert_eq!(desktop.focus(), Some(0));
    assert_eq!(right_click(&mut desktop, task), None);
}

#[test]
fn keyboard_window_menu_reuses_geometry_actions_and_dismisses_on_client_exit() {
    let mut desktop = desktop();
    let frame = desktop.window(1).frame;
    let menu = Key::Navigation(NavigationKey::WindowMenu);
    let down = Key::Navigation(NavigationKey::Down);
    let enter = Key::Byte(b'\r');
    assert_eq!(
        desktop.window_menu_key(menu).event,
        Some(Event::WindowMenu {
            window: 1,
            open: true
        })
    );
    assert_eq!(
        desktop.window_shortcut(NavigationKey::CloseWindow).event,
        None
    );
    desktop.window_menu_key(down);
    assert_eq!(
        desktop.window_menu_key(enter).event,
        Some(Event::Window {
            window: 1,
            action: WindowAction::Maximized
        })
    );
    desktop.window_menu_key(menu);
    desktop.window_menu_key(down);
    assert_eq!(
        desktop.window_menu_key(enter).event,
        Some(Event::Window {
            window: 1,
            action: WindowAction::Restored
        })
    );
    assert_eq!(desktop.window(1).frame, frame);
    desktop.window_menu_key(menu);
    let item = desktop.window_menu_item(WindowMenuItem::Close);
    assert_eq!(desktop.close_window(1).intersect(item), item);
    assert!(!desktop.window_menu_open());
}

#[test]
fn release_off_a_button_cancels_it_and_dragging_a_maximized_title_restores_it() {
    let mut desktop = desktop();
    let close = desktop.control(1, Control::Close);
    aim(&mut desktop, close);
    desktop.pointer(step(0, 0, LEFT));
    assert!(matches!(
        desktop.pointer(step(-100, 50, 0)).event,
        Some(Event::Release { moved: None, .. })
    ));
    assert_eq!(desktop.window(1).visibility(), Visibility::Visible);
    let maximize = desktop.control(1, Control::Maximize);
    assert_action(&mut desktop, maximize, WindowAction::Maximized);
    aim(&mut desktop, Rect::new(400, 7, 1, 1));
    desktop.pointer(step(0, 0, LEFT));
    desktop.pointer(step(0, 0, 0));
    assert!(desktop.window(1).maximized());

    desktop.pointer(step(0, 0, LEFT));
    desktop.pointer(step(40, 40, LEFT));
    assert_eq!(desktop.window(1).frame, Rect::new(290, 40, 300, 225));
    desktop.pointer(step(20, 10, 0));
    assert_eq!(desktop.window(1).frame, Rect::new(310, 50, 300, 225));
    assert!(!desktop.window(1).maximized());
}

#[test]
fn opted_in_window_stays_open_until_completion_or_a_second_close() {
    let mut desktop = desktop();
    let close = desktop.control(1, Control::Close);
    let task = desktop.task_button(1);
    desktop.enable_graceful_close(1);
    assert_action(&mut desktop, close, WindowAction::Closing);
    assert!(desktop.closing(1));
    assert_eq!(desktop.window(1).visibility(), Visibility::Visible);
    assert_eq!(desktop.focus(), Some(1));

    // A later frame from the same client cannot re-arm its close.
    desktop.enable_graceful_close(1);
    assert_action(&mut desktop, close, WindowAction::Closed);
    assert!(!desktop.closing(1));
    assert_eq!(desktop.focus(), Some(0));
    assert_action(&mut desktop, task, WindowAction::Opened);
    assert_action(&mut desktop, close, WindowAction::Closed);

    assert_action(&mut desktop, task, WindowAction::Opened);
    desktop.enable_graceful_close(1);
    assert_action(&mut desktop, close, WindowAction::Closing);
    assert!(!desktop.close_window(1).is_empty());
    assert_eq!(desktop.window(1).visibility(), Visibility::Closed);
    assert_eq!(desktop.focus(), Some(0));
}

#[test]
fn preferred_initial_size_obeys_work_area_and_user_geometry() {
    let mut desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    let before = desktop.window(1).frame;
    let configure = |desktop: &mut Desktop, width, height| {
        desktop.configure_window(
            1,
            WindowOptions {
                preferred_extent: Extent::new(width, height),
                ..WindowOptions::default()
            },
            2,
        )
    };
    let damage = configure(&mut desktop, 260, 116);
    let placed = Rect::new(before.x, before.y, 524, 258);
    assert_eq!(desktop.window(1).frame, placed);
    assert_eq!(damage, placed.union(before));
    let full = Rect::new(0, 0, 1280, 776);
    assert_eq!(configure(&mut desktop, 4095, 4095), full);
    assert_eq!(desktop.window(1).frame, full);

    let bar = desktop.control(1, Control::Maximize);
    assert_action(&mut desktop, bar, WindowAction::Maximized);
    assert_action(&mut desktop, bar, WindowAction::Restored);
    assert!(configure(&mut desktop, 260, 116).is_empty());
    assert_eq!(desktop.window(1).frame, full);
}

#[test]
fn title_drag_previews_and_places_windows_without_losing_the_floating_frame() {
    let mut desktop = Desktop::new(desktop::geometry(801, 601, 1)).unwrap();
    let original = desktop.window(1).frame;
    let work_height = desktop.taskbar().y;
    let left = Rect::new(0, 0, 400, work_height);
    let right = Rect::new(400, 0, 401, work_height);
    let full = left.union(right);
    desktop.key(b'n');

    aim(
        &mut desktop,
        Rect::new(original.x + 30, original.y + 4, 1, 1),
    );
    desktop.pointer(step(0, 0, LEFT));
    assert_eq!(desktop.snap_preview(), None);
    let (x, _) = desktop.cursor();
    let update = desktop.pointer(step(-(x as i16), 0, LEFT));
    assert_eq!(desktop.snap_preview(), Some(left));
    assert_eq!(update.damage.intersect(left), left);
    assert_eq!(desktop.window(1).frame.width, original.width);

    let update = desktop.pointer(step(800, 0, LEFT));
    assert_eq!(desktop.snap_preview(), Some(right));
    assert_eq!(update.damage.intersect(full), full);
    assert_eq!(
        desktop.pointer(step(0, 0, 0)).event,
        Some(Event::Window {
            window: 1,
            action: WindowAction::SnappedRight
        }),
    );
    assert_eq!(desktop.snap_preview(), None);
    assert_eq!(desktop.window(1).frame, right);
    assert!(!desktop.window(1).maximized());
    assert_ne!(
        desktop.hit(right.x + right.width - 1, right.height - 1),
        Target::Resize(1)
    );

    let restore = desktop.control(1, Control::Maximize);
    assert_action(&mut desktop, restore, WindowAction::Restored);
    assert_eq!(desktop.window(1).frame, original);
    assert_eq!(desktop.window(1).text(), b"n");
}

#[test]
fn moving_away_or_closing_clears_a_pending_placement() {
    let mut desktop = desktop();
    let frame = desktop.window(1).frame;
    aim(&mut desktop, Rect::new(frame.x + 40, frame.y + 4, 1, 1));
    desktop.pointer(step(0, 0, LEFT));
    let (_, y) = desktop.cursor();
    let update = desktop.pointer(step(0, -(y as i16), LEFT));
    let preview = desktop.snap_preview().unwrap();
    assert_eq!(update.damage.intersect(preview), preview);
    assert_eq!(preview, Rect::new(0, 0, 800, desktop.taskbar().y));
    let update = desktop.pointer(step(0, 30, LEFT));
    assert_eq!(desktop.snap_preview(), None);
    assert_eq!(update.damage.intersect(preview), preview);
    assert!(matches!(
        desktop.pointer(step(0, 0, 0)).event,
        Some(Event::Release { .. })
    ));
    assert_eq!(desktop.window(1).frame.width, frame.width);

    let frame = desktop.window(1).frame;
    aim(&mut desktop, Rect::new(frame.x + 40, frame.y + 4, 1, 1));
    desktop.pointer(step(0, 0, LEFT));
    let (_, y) = desktop.cursor();
    desktop.pointer(step(0, -(y as i16), LEFT));
    assert_eq!(desktop.snap_preview(), Some(preview));
    assert_eq!(desktop.close_window(1).intersect(preview), preview);
    assert_eq!(desktop.snap_preview(), None);
    assert!(matches!(
        desktop.pointer(step(0, 0, 0)).event,
        Some(Event::Release { moved: None, .. })
    ));
}

fn aim(desktop: &mut Desktop, target: Rect) {
    let (x, y) = desktop.cursor();
    desktop.pointer(step(
        (target.x + target.width / 2) as i16 - x as i16,
        (target.y + target.height / 2) as i16 - y as i16,
        0,
    ));
}

fn click(desktop: &mut Desktop, target: Rect) -> Event {
    aim(desktop, target);
    desktop.pointer(step(0, 0, LEFT));
    desktop.pointer(step(0, 0, 0)).event.unwrap()
}

fn assert_action(desktop: &mut Desktop, target: Rect, action: WindowAction) {
    assert_eq!(click(desktop, target), Event::Window { window: 1, action });
}

#[test]
fn launcher_opens_an_independent_window_and_reuses_its_closed_slot() {
    let mut desktop = desktop();
    desktop.enable_notes();
    let button = desktop.launcher_button();
    let task = desktop.task_button(2);
    assert_eq!(desktop.hit(task.x, task.y), Target::Desktop);
    desktop.key(b'o');

    assert_eq!(click(&mut desktop, button), Event::Launcher { open: true });
    let notes = desktop.launcher_item(App::Notes);
    assert_eq!(
        click(&mut desktop, notes),
        Event::Window {
            window: 2,
            action: WindowAction::Opened
        }
    );
    assert_eq!(desktop.window(2).application(), App::Notes);
    assert_eq!(desktop.focus(), Some(2));
    assert_eq!(desktop.hit(task.x, task.y), Target::Taskbar(2));
    desktop.key(b'n');
    assert_eq!(desktop.window(1).text(), b"o");
    assert_eq!(desktop.window(2).text(), b"n");

    // Demo windows take the rest; then the launcher opens nothing more.
    for window in 3..WINDOWS {
        assert_eq!(click(&mut desktop, button), Event::Launcher { open: true });
        let demo = desktop.launcher_item(App::Demo);
        assert_eq!(
            click(&mut desktop, demo),
            Event::Window {
                window,
                action: WindowAction::Opened
            }
        );
    }
    assert_eq!(click(&mut desktop, button), Event::Launcher { open: true });
    let demo = desktop.launcher_item(App::Demo);
    assert!(matches!(
        click(&mut desktop, demo),
        Event::Release { moved: None, .. }
    ));
    assert_eq!(desktop.focus(), Some(WINDOWS - 1));
    assert!(desktop.launcher_open());
    assert_eq!(
        desktop.dismiss_launcher().event,
        Some(Event::Launcher { open: false })
    );
    for window in (3..WINDOWS).rev() {
        let close = desktop.control(window, Control::Close);
        click(&mut desktop, close);
    }
    assert_eq!(desktop.focus(), Some(2));

    let minimize = desktop.control(2, Control::Minimize);
    assert_eq!(
        click(&mut desktop, minimize),
        Event::Window {
            window: 2,
            action: WindowAction::Minimized
        }
    );
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(
        click(&mut desktop, task),
        Event::Window {
            window: 2,
            action: WindowAction::Restored
        }
    );
    assert_eq!(desktop.window(2).text(), b"n");
    let close = desktop.control(2, Control::Close);
    click(&mut desktop, close);
    assert_eq!(desktop.hit(task.x, task.y), Target::Desktop);

    click(&mut desktop, button);
    let demo = desktop.launcher_item(App::Demo);
    assert_eq!(
        click(&mut desktop, demo),
        Event::Window {
            window: 2,
            action: WindowAction::Opened
        }
    );
    assert_eq!(desktop.window(2).application(), App::Demo);
    assert!(desktop.window(2).text().is_empty());
    assert_eq!(desktop.window(1).text(), b"o");
}

#[test]
fn launcher_dismisses_over_a_window_without_starting_a_client_gesture() {
    let mut desktop = desktop();
    let button = desktop.launcher_button();
    click(&mut desktop, button);
    let body = Rect::new(100, 200, 1, 1);
    aim(&mut desktop, body);
    assert_eq!(
        desktop.hovered_surface(2, |_| Some(nova_abi::surface::RASTER_EXTENT)),
        None
    );
    let press = desktop.pointer(step(0, 0, LEFT));
    assert!(matches!(
        press.event,
        Some(Event::Press {
            target: Target::DismissLauncher,
            ..
        })
    ));
    assert_eq!(
        desktop.pointer(step(0, 0, 0)).event,
        Some(Event::Launcher { open: false })
    );
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(desktop.hit(body.x, body.y), Target::Body(0));
}

#[test]
fn appearance_panel_requests_theme_without_changing_client_focus() {
    let mut desktop = desktop();
    let apps = desktop.launcher_button();
    let settings = desktop.settings_button();
    let contrast = desktop.theme_choice(Theme::Contrast);
    assert_eq!(desktop.settings_key(b'2'), None);
    assert_eq!(click(&mut desktop, apps), Event::Launcher { open: true });
    assert_eq!(
        click(&mut desktop, settings),
        Event::Settings { open: true }
    );
    assert!(!desktop.launcher_open());
    assert_eq!(desktop.settings_key(b'2'), Some(Theme::Contrast));
    assert_eq!(desktop.settings_key(b'a'), None);
    assert_eq!(
        click(&mut desktop, contrast),
        Event::ChooseTheme(Theme::Contrast)
    );
    assert_eq!(desktop.theme(), Theme::Default);
    assert_eq!(
        desktop.set_theme(Theme::Contrast, ThemeStatus::Saved),
        Rect::new(0, 0, 800, 600),
    );
    assert_eq!(desktop.theme_status(), ThemeStatus::Saved);
    assert_eq!(
        click(&mut desktop, Rect::new(100, 200, 1, 1)),
        Event::Settings { open: false }
    );
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(desktop.theme(), Theme::Contrast);
}

#[test]
fn rectangles_union_and_intersect() {
    let a = Rect::new(10, 10, 10, 10);
    let b = Rect::new(15, 5, 10, 10);
    assert_eq!(a.union(b), Rect::new(10, 5, 15, 15));
    assert_eq!(a.intersect(b), Rect::new(15, 10, 5, 5));
    assert!(a.intersect(Rect::new(20, 10, 5, 5)).is_empty());
    assert_eq!(Rect::default().union(a), a);
    assert_eq!(a.union(Rect::default()), a);
}

#[test]
fn a_wheel_mouse_sends_four_byte_packets_with_signed_notches() {
    let mut decoder = PacketDecoder::with_wheel();
    assert!(decoder.has_wheel());
    let packets: Vec<_> = [
        0x08, 0, 0, 0xff, // one notch away from the user
        0x09, 2, 0, 3, // left button, right, three notches toward the user
    ]
    .into_iter()
    .filter_map(|byte| decoder.push(byte))
    .collect();
    assert_eq!(
        packets,
        [
            Packet {
                dx: 0,
                dy: 0,
                buttons: 0,
                wheel: -1,
            },
            Packet {
                dx: 2,
                dy: 0,
                buttons: LEFT,
                wheel: 3,
            },
        ]
    );
    // A three-byte decoder never reports the wheel.
    assert!(!PacketDecoder::default().has_wheel());
}

#[test]
fn the_wheel_over_a_body_reports_without_changing_focus_or_order() {
    let mut desktop = desktop();
    // Over the back window's body, clear of the front window.
    desktop.pointer(step(-300, -100, 0));
    assert_eq!(desktop.hit(100, 200), Target::Body(0));
    let turn = |desktop: &mut Desktop, buttons, wheel| {
        desktop
            .pointer(Packet {
                dx: 0,
                dy: 0,
                buttons,
                wheel,
            })
            .event
    };
    assert_eq!(turn(&mut desktop, 0, 2), Some(Event::Wheel { delta: 2 }));
    assert_eq!(desktop.focus(), Some(1));
    assert_eq!(desktop.order().collect::<Vec<_>>(), [0, 1]);
    // Not over a title, nor while the button is held.
    desktop.pointer(step(0, -95, 0));
    assert_eq!(desktop.hit(100, 105), Target::Title(0));
    assert_eq!(turn(&mut desktop, 0, -1), None);
    desktop.pointer(step(0, 95, 0));
    turn(&mut desktop, LEFT, 0);
    assert_eq!(turn(&mut desktop, LEFT, 1), None);
    turn(&mut desktop, 0, 0);
    assert_eq!(turn(&mut desktop, 0, -1), Some(Event::Wheel { delta: -1 }));
}
