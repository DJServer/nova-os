use nova_abi::{
    desktop::{Desktop, Event, Geometry, Rect, TEXT, Target},
    pointer::{LEFT, Packet, PacketDecoder, RIGHT},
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
                buttons: 0
            },
            Packet {
                dx: -5,
                dy: 3,
                buttons: LEFT
            },
            Packet {
                dx: 0,
                dy: 0,
                buttons: RIGHT
            },
            Packet {
                dx: 0,
                dy: 127,
                buttons: 0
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
            buttons: LEFT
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
            buttons: LEFT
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
    Packet { dx, dy, buttons }
}

#[test]
fn layout_overlaps_two_windows_with_the_second_in_front() {
    let desktop = desktop();
    assert_eq!(desktop.window(0).frame, Rect::new(80, 100, 300, 225));
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 300, 225));
    assert_eq!(desktop.order(), [0, 1]);
    assert_eq!(desktop.focus(), 1);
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
    assert_eq!(desktop.window(1).frame, Rect::new(500, 576, 300, 225));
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
    assert_eq!(desktop.hit(368, 195), Target::Title(1));
    assert_eq!(desktop.hit(368, 223), Target::Resize(1));
    desktop.pointer(step(0, 0, LEFT));
    for _ in 0..5 {
        desktop.pointer(step(127, 127, LEFT));
    }
    assert_eq!(desktop.window(1).frame, Rect::new(320, 180, 480, 420));
    assert_eq!(desktop.focus(), 1);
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
    assert_eq!(desktop.order(), [1, 0]);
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
    assert_eq!(desktop.order(), [1, 0]);
    assert_eq!(desktop.focus(), 0);
    assert_eq!(press.damage, Rect::new(80, 100, 540, 305));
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
    assert_eq!(desktop.focus(), 0);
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
