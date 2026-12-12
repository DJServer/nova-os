use std::sync::atomic::{AtomicU32, Ordering};

use nova_abi::{
    desktop::{self, Content, Desktop, Rect, colors},
    keyboard::NavigationKey,
    paint::{Canvas, draw_text},
    surface::{
        self, ACKNOWLEDGED, EVENT_HEAD, EVENT_TAIL, EVENTS, Event, Extent, HEIGHT, Image, Layout,
        OPEN_EXTENT_WORD, OPEN_TITLE_WORD, PRESENTED, PROTOCOL_WORD, RASTER_EXTENT, SIZE_WORD,
        Surface, SurfaceCanvas, WIDTH, WORDS, WindowOptions, WindowTitle,
    },
};

fn words() -> Vec<AtomicU32> {
    (0..WORDS).map(|_| AtomicU32::new(0)).collect()
}

#[test]
fn surfaces_need_every_word() {
    let short: Vec<_> = (0..WORDS - 1).map(|_| AtomicU32::new(0)).collect();
    assert!(Surface::new(&short).is_none());
    let words = words();
    assert!(Surface::new(&words).is_some());
    assert_eq!(surface::CLIPBOARD - surface::PIXELS, WIDTH * HEIGHT);
    assert!(WORDS * 4 <= surface::PAGES as usize * 4096);
}

#[test]
fn presentation_waits_for_the_acknowledgement() {
    let words = words();
    let client = Surface::new(&words).unwrap();
    let server = Surface::new(&words).unwrap();
    assert!(client.may_draw());
    assert_eq!(server.presented(), 0);
    assert_eq!(client.present(client.canvas(Layout::Raster)), 1);
    assert!(!client.may_draw());
    assert_eq!(server.presented(), 1);
    server.acknowledge(1);
    assert!(client.may_draw());
    assert_eq!(client.present(client.canvas(Layout::Raster)), 2);
    assert_eq!(words[PRESENTED].load(Ordering::Relaxed), 2);
    assert_eq!(words[ACKNOWLEDGED].load(Ordering::Relaxed), 1);
    // Frame numbers wrap.
    words[PRESENTED].store(u32::MAX, Ordering::Relaxed);
    assert_eq!(client.present(client.canvas(Layout::Raster)), 0);
}

#[test]
fn buffered_raster_keeps_the_in_flight_frame_and_publishes_the_latest_paint() {
    let words = words();
    let shared = Surface::new(&words).unwrap();
    let private = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    let copy = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    let mut front = shared.canvas(Layout::Raster);
    front.fill_rect(0, 0, 2, 1, 7);
    assert_eq!(shared.present(front), 1);

    let mut buffered = SurfaceCanvas::buffered(&private, Layout::Raster);
    buffered.fill_rect(1, 0, 1, 1, 8);
    assert_eq!(shared.try_present_buffered(&buffered), None);
    let mut latest = SurfaceCanvas::buffered(&private, Layout::Raster);
    latest.fill_rect(0, 0, 1, 1, 9);
    assert_eq!(shared.try_present_buffered(&latest), None);
    assert_eq!(shared.presented(), 1);
    assert!(shared.copy_frame(Layout::Raster, &copy).is_some());
    assert_eq!([copy.pixel(0, 0), copy.pixel(1, 0)], [7, 7]);

    shared.acknowledge(1);
    assert_eq!(shared.try_present_buffered(&latest), Some(2));
    assert!(shared.copy_frame(Layout::Raster, &copy).is_some());
    assert_eq!([copy.pixel(0, 0), copy.pixel(1, 0)], [9, 0]);
}

#[test]
fn buffered_commands_publish_the_latest_extent_and_command_count_together() {
    let words = words();
    let shared = Surface::new(&words).unwrap();
    let private = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    let copy = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    let small = Layout::Commands(Extent::new(10, 10).unwrap());
    let wide = Layout::Commands(Extent::new(20, 10).unwrap());
    let mut first = shared.canvas(small);
    first.fill_rect(0, 0, 10, 10, 1);
    first.text(1, 1, 2, b"X");
    assert_eq!(shared.present(first), 1);

    let mut pending = SurfaceCanvas::buffered(&private, wide);
    pending.fill_rect(10, 0, 10, 10, 3);
    assert_eq!(shared.try_present_buffered(&pending), None);
    assert!(shared.copy_frame(wide, &copy).is_none());
    assert!(shared.copy_frame(small, &copy).is_some());
    assert_eq!(copy[0].load(Ordering::Relaxed), 2);

    shared.acknowledge(1);
    assert_eq!(shared.try_present_buffered(&pending), Some(2));
    assert!(shared.copy_frame(small, &copy).is_none());
    let frame = shared.copy_frame(wide, &copy).unwrap();
    assert_eq!(frame.extent(), wide.extent());
    assert_eq!(copy[0].load(Ordering::Relaxed), 1);
    assert_eq!(copy[1].load(Ordering::Relaxed), 10);
    assert_eq!(copy[3].load(Ordering::Relaxed), 3);
}

fn key(byte: u8) -> Option<Option<Event>> {
    Some(Some(Event::Key(byte)))
}

#[test]
fn events_pass_in_order_and_a_full_ring_drops_them() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    assert_eq!(surface.next_event(), None);
    for byte in 0..EVENTS as u8 {
        assert!(surface.send_event(Event::Key(b'a' + byte)));
    }
    assert!(!surface.send_event(Event::Focus(true)));
    assert_eq!(surface.next_event(), key(b'a'));
    assert!(surface.send_event(Event::Focus(true)));
    for byte in 1..EVENTS as u8 {
        assert_eq!(surface.next_event(), key(b'a' + byte));
    }
    assert_eq!(surface.next_event(), Some(Some(Event::Focus(true))));
    assert_eq!(surface.next_event(), None);
    assert_eq!(words[EVENT_HEAD].load(Ordering::Relaxed), EVENTS as u32 + 1);
    assert_eq!(words[EVENT_TAIL].load(Ordering::Relaxed), EVENTS as u32 + 1);

    // Counters wrap, and a tail ahead of the head only looks full.
    assert!(surface::ring_has_room(3, u32::MAX - 2));
    assert!(!surface::ring_has_room(13, u32::MAX - 2));
    assert!(!surface::ring_has_room(0, 1));
    words[EVENT_HEAD].store(u32::MAX, Ordering::Relaxed);
    words[EVENT_TAIL].store(u32::MAX, Ordering::Relaxed);
    assert!(surface.send_event(Event::Key(b'x')));
    assert!(surface.send_event(Event::Press { x: 95, y: 39 }));
    assert_eq!(surface.next_event(), key(b'x'));
    assert_eq!(
        surface.next_event(),
        Some(Some(Event::Press { x: 95, y: 39 }))
    );
    words[EVENT_TAIL].store(5, Ordering::Relaxed);
    words[EVENT_HEAD].store(1, Ordering::Relaxed);
    assert!(!surface.send_event(Event::Key(b'z')));

    // A word the protocol does not know is consumed and reported as such.
    words[EVENT_HEAD].store(1, Ordering::Relaxed);
    words[EVENT_TAIL].store(0, Ordering::Relaxed);
    words[surface::event_word(0)].store(0xf000_0000, Ordering::Relaxed);
    assert_eq!(surface.next_event(), Some(None));
    assert_eq!(surface.next_event(), None);
}

#[test]
fn events_round_trip_through_one_word() {
    for event in [
        Event::Key(b'a'),
        Event::Key(8),
        Event::Focus(true),
        Event::Focus(false),
        Event::Press { x: 0, y: 0 },
        Event::Press { x: 95, y: 39 },
        Event::Press { x: 4095, y: 4095 },
        Event::Resize(Extent::new(641, 384).unwrap()),
    ] {
        assert_eq!(Event::decode(event.encode()), Some(event));
    }
    assert_eq!(Event::Key(b'a').encode(), 0x1000_0061);
    assert_eq!(Event::Focus(true).encode(), 0x2000_0001);
    assert_eq!(Event::Press { x: 60, y: 30 }.encode(), 0x3003_c01e);
    for word in [
        0,
        0x1000_0100,
        0x2000_0002,
        0x3100_0000,
        0x6100_0000,
        0x9000_0020,
        0x9001_0000,
        0x9100_1001,
        u32::MAX,
    ] {
        assert_eq!(Event::decode(word), None, "{word:#x}");
    }
}

#[test]
fn clients_check_the_protocol_and_size() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    assert_eq!(surface.initial_layout(), None);
    surface.initialize(Layout::Raster);
    assert_eq!(surface.initial_layout(), Some(Layout::Raster));
    assert_eq!(words[PROTOCOL_WORD].load(Ordering::Relaxed), 0x4e53_0006);
    assert_eq!(words[SIZE_WORD].load(Ordering::Relaxed), 40 << 16 | 96);
    for old in [
        0x4e53_0001,
        0x4e53_0002,
        0x4e53_0003,
        0x4e53_0004,
        0x4e53_0005,
    ] {
        words[PROTOCOL_WORD].store(old, Ordering::Relaxed);
        assert_eq!(surface.initial_layout(), None);
    }
    surface.initialize(Layout::Raster);
    words[SIZE_WORD].store(40 << 16 | 95, Ordering::Relaxed);
    assert_eq!(surface.initial_layout(), None);
}

#[test]
fn negotiated_close_does_not_depend_on_the_input_ring_or_frame_ack() {
    let words = words();
    let client = Surface::new(&words).unwrap();
    let server = Surface::new(&words).unwrap();
    assert!(
        !client.accept_close_notification(),
        "an older server has no offer"
    );
    server.initialize(Layout::Raster);
    assert!(
        !server.accepts_close_notification(),
        "an older client leaves its word zero"
    );
    assert!(client.accept_close_notification());
    assert!(server.accepts_close_notification());
    assert!(!client.close_requested());

    for _ in 0..EVENTS {
        assert!(server.send_event(Event::Key(b'x')));
    }
    assert!(!server.send_event(Event::Key(b'y')));
    assert_eq!(client.present(client.canvas(Layout::Raster)), 1);
    assert!(!client.may_draw());
    server.request_close();
    assert!(client.close_requested());
    assert!(!client.accept_close_notification());
    assert_eq!(client.next_event(), key(b'x'));
    assert_eq!(server.presented(), 1);
}

#[test]
fn opening_options_round_trip_and_validate_properties_independently() {
    let words = words();
    let client = Surface::new(&words).unwrap();
    let server = Surface::new(&words).unwrap();
    let layout = Layout::Commands(Extent::new(212, 90).unwrap());
    server.initialize(layout);
    assert_eq!(server.window_options(), WindowOptions::default());
    for invalid in ["", "  ", "a\0b", "a\nb", "Рус", "123456789012345678901"] {
        assert!(WindowTitle::new(invalid).is_none());
    }

    let options = WindowOptions {
        title: WindowTitle::new("12345678901234567890"),
        preferred_extent: Extent::new(260, 116),
    };
    client.set_window_options(options);
    client.present(client.canvas(layout));
    assert_eq!(server.presented(), 1);
    assert_eq!(server.initial_layout(), Some(layout));
    assert_eq!(server.window_options(), options);
    assert_eq!(
        words[OPEN_TITLE_WORD].load(Ordering::Relaxed),
        u32::from_le_bytes(*b"1234")
    );

    words[OPEN_EXTENT_WORD].store(116 << 16 | 4096, Ordering::Relaxed);
    assert_eq!(
        server.window_options(),
        WindowOptions {
            preferred_extent: None,
            ..options
        }
    );
    words[OPEN_EXTENT_WORD].store(116 << 16 | 260, Ordering::Relaxed);
    words[OPEN_TITLE_WORD].store(u32::from_le_bytes(*b"a\0b!"), Ordering::Relaxed);
    assert_eq!(
        server.window_options(),
        WindowOptions {
            title: None,
            ..options
        }
    );
}

#[test]
fn the_surface_canvas_clips_to_the_surface() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let mut canvas = surface.canvas(Layout::Raster);
    canvas.fill_rect(WIDTH - 2, HEIGHT - 1, 10, 10, 7);
    canvas.fill_rect(WIDTH, 0, 4, 4, 9);
    canvas.fill_rect(usize::MAX, usize::MAX, 4, 4, 9);
    draw_text(&mut canvas, WIDTH - 3, 0, 1, 5, b"W");
    let pixels: Vec<u32> = words[surface::PIXELS..surface::CLIPBOARD]
        .iter()
        .map(|pixel| pixel.load(Ordering::Relaxed))
        .collect();
    let last = WIDTH * HEIGHT - 1;
    assert_eq!(&pixels[last - 1..], [7, 7]);
    assert_eq!(pixels.iter().filter(|&&pixel| pixel == 7).count(), 2);
    assert!(!pixels.contains(&9));
    assert!(pixels.contains(&5));
    // The header stays untouched.
    assert!(
        words[..surface::PIXELS]
            .iter()
            .all(|word| word.load(Ordering::Relaxed) == 0)
    );
}

struct Pixels {
    width: usize,
    height: usize,
    data: Vec<u32>,
    calls: usize,
}

impl Pixels {
    fn at(&self, x: usize, y: usize) -> u32 {
        self.data[y * self.width + x]
    }
}

impl Canvas for Pixels {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        self.calls += 1;
        for row in y..(y + height).min(self.height) {
            for column in x..(x + width).min(self.width) {
                self.data[row * self.width + column] = rgb;
            }
        }
    }
}

/// A surface with a stripe pattern: one column of 0xa0 + row at x = 10 on a
/// 0x11 background.
fn pattern() -> [u32; WIDTH * HEIGHT] {
    let mut image = [0x11; WIDTH * HEIGHT];
    for y in 0..HEIGHT {
        image[y * WIDTH + 10] = 0xa0 + y as u32;
    }
    image
}

/// The surfaces of the first three windows, the rest without one.
fn first_three<T: Copy>(first: [Option<T>; 3]) -> [Option<T>; desktop::WINDOWS] {
    core::array::from_fn(|index| first.get(index).copied().flatten())
}

fn render(
    width: usize,
    height: usize,
    scale: usize,
    surfaces: [Option<&dyn Image>; desktop::WINDOWS],
) -> (Pixels, Desktop) {
    let desktop = Desktop::new(desktop::geometry(width, height, scale)).unwrap();
    let mut pixels = Pixels {
        width,
        height,
        data: vec![0; width * height],
        calls: 0,
    };
    desktop::render_with(
        &mut pixels,
        &desktop,
        Rect::new(0, 0, width, height),
        scale,
        surfaces.map(|image| image.map(Content::Raster)),
    );
    (pixels, desktop)
}

#[test]
fn render_with_shows_a_surface_in_its_window_body() {
    let image = pattern();
    let (pixels, desktop) = render(1280, 800, 2, first_three([None, Some(&image), None]));
    let title = desktop.geometry().title;
    let frame = desktop.window(1).frame;
    let (left, top) = (frame.x + 2, frame.y + title);
    // Each surface pixel covers a scale-sized square.
    assert_eq!(pixels.at(left, top), 0x11);
    assert_eq!(pixels.at(left + 2 * 95 + 1, top + 2 * 39 + 1), 0x11);
    assert_eq!(pixels.at(left + 20, top), 0xa0);
    assert_eq!(pixels.at(left + 21, top + 2 * 7 + 1), 0xa7);
    assert_eq!(pixels.at(left + 22, top), 0x11);
    // The rest of the body keeps the body color, without window text.
    assert_eq!(pixels.at(left + 2 * WIDTH, top), colors::BODY);
    assert_eq!(pixels.at(left, top + 2 * HEIGHT), colors::BODY);
    // The other window has no surface.
    let first = desktop.window(0).frame;
    assert_eq!(pixels.at(first.x + 2, first.y + title), colors::BODY);

    // Runs of equal pixels merge: three rectangles per surface row.
    let (plain, _) = render(1280, 800, 2, [None; desktop::WINDOWS]);
    assert_eq!(pixels.calls, plain.calls + 3 * HEIGHT);
}

#[test]
fn render_with_clips_a_surface_to_its_window() {
    let image = [0x22; WIDTH * HEIGHT];
    let (pixels, desktop) = render(320, 200, 2, first_three([Some(&image), Some(&image), None]));
    let title = desktop.geometry().title;
    for index in 0..2 {
        let frame = desktop.window(index).frame;
        let body = Rect::new(
            frame.x + 2,
            frame.y + title,
            frame.width - 4,
            frame.height - title - 2,
        );
        // The surface fills what fits of the body and nothing outside it.
        assert!(body.width < 2 * WIDTH && body.height < 2 * HEIGHT);
        assert_eq!(
            pixels.at(frame.x + 1, frame.y + frame.height - 1),
            colors::BORDER
        );
        assert_eq!(
            pixels.at(frame.x + frame.width - 1, frame.y + title),
            colors::BORDER
        );
    }
    let front = desktop.window(1).frame;
    assert_eq!(pixels.at(front.x + 2, front.y + title), 0x22);
    let painted = (0..200)
        .flat_map(|y| (0..320).map(move |x| (x, y)))
        .filter(|&(x, y)| pixels.at(x, y) == 0x22)
        .all(|(x, y)| {
            (0..2).any(|index| {
                let frame = desktop.window(index).frame;
                Rect::new(
                    frame.x + 2,
                    frame.y + title,
                    frame.width - 4,
                    frame.height - title - 2,
                )
                .contains(x, y)
            })
        });
    assert!(painted);
}

#[test]
fn surface_points_follow_the_rendered_surface() {
    let desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    let title = desktop.geometry().title;
    let frame = desktop.window(1).frame;
    let (left, top) = (frame.x + 2, frame.y + title);
    let point = |x, y| desktop::surface_point(&desktop, 1, x, y, 2, RASTER_EXTENT);
    assert_eq!(point(left, top), Some((0, 0)));
    assert_eq!(point(left + 1, top + 1), Some((0, 0)));
    assert_eq!(point(left + 121, top + 61), Some((60, 30)));
    assert_eq!(point(left + 191, top + 79), Some((95, 39)));
    // Past the surface, on the border or in the title there is no pixel.
    assert_eq!(point(left + 192, top), None);
    assert_eq!(point(left, top + 80), None);
    assert_eq!(point(left - 1, top), None);
    assert_eq!(point(left, top - 1), None);
    assert_eq!(
        desktop::surface_point(&desktop, 1, left, top, 0, RASTER_EXTENT),
        None
    );

    // The point names the pixel that render_with draws there.
    let mut image = [0; WIDTH * HEIGHT];
    image[30 * WIDTH + 60] = 0x77;
    let (pixels, _) = render(1280, 800, 2, first_three([None, Some(&image), None]));
    assert_eq!(pixels.at(left + 121, top + 61), 0x77);
    assert_eq!(pixels.at(left + 119, top + 61), 0);
}

#[test]
fn surface_points_clamp_to_the_shown_surface() {
    let desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    let title = desktop.geometry().title;
    let frame = desktop.window(0).frame;
    let (left, top) = (frame.x + 2, frame.y + title);
    let clamp = |x, y| desktop::surface_clamp(&desktop, 0, x, y, 2, RASTER_EXTENT);
    assert_eq!(clamp(left + 121, top + 61), Some((60, 30)));
    assert_eq!(clamp(left + 240, top + 21), Some((95, 10)));
    assert_eq!(clamp(0, 0), Some((0, 0)));
    assert_eq!(clamp(usize::MAX, usize::MAX), Some((95, 39)));
    assert_eq!(
        desktop::surface_clamp(&desktop, 0, left, top, 0, RASTER_EXTENT),
        None
    );
}

#[test]
fn a_surface_grab_reports_each_new_pixel_until_release() {
    let desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    let title = desktop.geometry().title;
    let frame = desktop.window(0).frame;
    let (left, top) = (frame.x + 2, frame.y + title);
    // A press off the surface grabs nothing.
    assert_eq!(
        desktop::SurfaceGrab::press(&desktop, 0, left + 300, top + 1, 2, RASTER_EXTENT),
        None
    );
    let (mut grab, pressed) =
        desktop::SurfaceGrab::press(&desktop, 0, left + 21, top + 61, 2, RASTER_EXTENT).unwrap();
    assert_eq!((grab.window(), pressed), (0, (10, 30)));
    // Moving within the same pixel reports nothing.
    assert_eq!(grab.motion(&desktop, left + 20, top + 60, 2), None);
    assert_eq!(
        grab.motion(&desktop, left + 81, top + 61, 2),
        Some((40, 30))
    );
    assert_eq!(
        grab.motion(&desktop, left + 81, top + 21, 2),
        Some((40, 10))
    );
    // Off the surface the pixel is clamped, and stays put until it changes.
    assert_eq!(
        grab.motion(&desktop, left + 241, top + 21, 2),
        Some((95, 10))
    );
    assert_eq!(grab.motion(&desktop, left + 301, top + 21, 2), None);
    assert_eq!(grab.release(&desktop, left + 301, top + 21, 2), (95, 10));
}

#[test]
fn moves_and_releases_round_trip() {
    for event in [
        Event::Move { x: 0, y: 0 },
        Event::Move { x: 95, y: 39 },
        Event::Release { x: 4095, y: 4095 },
        Event::Release { x: 60, y: 30 },
    ] {
        assert_eq!(Event::decode(event.encode()), Some(event));
    }
    assert_eq!(Event::Move { x: 60, y: 30 }.encode(), 0x4003_c01e);
    assert_eq!(Event::Release { x: 60, y: 30 }.encode(), 0x5003_c01e);
    for word in [0x4100_0000, 0x5100_0000] {
        assert_eq!(Event::decode(word), None, "{word:#x}");
    }
}

#[test]
fn idle_events_leave_room_for_keyboard_input() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let hover = Event::Hover { x: 60, y: 30 };
    assert!(surface.send_event(Event::Key(b'x')));
    assert!(!surface.send_event_if_idle(hover));
    assert_eq!(surface.next_event(), key(b'x'));
    assert!(surface.send_event_if_idle(hover));
    assert!(!surface.send_event_if_idle(Event::Leave));
    assert!(surface.send_event(Event::Key(b'y')));
    assert_eq!(surface.next_event(), Some(Some(hover)));
    assert!(!surface.send_event_if_idle(Event::Leave));
    assert_eq!(surface.next_event(), key(b'y'));
    assert!(surface.send_event_if_idle(Event::Leave));
    assert_eq!(surface.next_event(), Some(Some(Event::Leave)));
}

#[test]
fn surface_navigation_codes_are_distinct_and_bounded() {
    let event = Event::Navigation(NavigationKey::Delete);
    assert_eq!(event.encode(), 0x8000_0007);
    assert_eq!(Event::decode(event.encode()), Some(event));
    for word in [
        0x8000_0000,
        0x8000_0008,
        0x8000_0009,
        0x8000_000a,
        0x8000_000b,
        0x8000_000c,
        0x8000_0101,
    ] {
        assert_eq!(Event::decode(word), None);
    }
}

#[test]
fn hover_and_leave_round_trip_with_bounded_payloads() {
    let hover = Event::Hover { x: 60, y: 30 };
    assert_eq!(hover.encode(), 0x6003_c01e);
    assert_eq!(Event::decode(hover.encode()), Some(hover));
    assert_eq!(Event::Leave.encode(), 0x7000_0000);
    assert_eq!(Event::decode(Event::Leave.encode()), Some(Event::Leave));
    assert_eq!(Event::decode(0x6100_0000), None);
    assert_eq!(Event::decode(0x7000_0001), None);
}

#[test]
fn wheel_events_round_trip_with_clamped_signed_notches() {
    for delta in [-8, -1, 1, 7] {
        let wheel = Event::Wheel {
            x: 60,
            y: 30,
            delta,
        };
        assert_eq!(Event::decode(wheel.encode()), Some(wheel));
    }
    assert_eq!(
        Event::Wheel {
            x: 1,
            y: 2,
            delta: 1
        }
        .encode(),
        0xa100_1002
    );
    assert_eq!(
        Event::decode(
            Event::Wheel {
                x: 1,
                y: 2,
                delta: 100
            }
            .encode()
        ),
        Some(Event::Wheel {
            x: 1,
            y: 2,
            delta: 7
        })
    );
    assert_eq!(
        Event::decode(
            Event::Wheel {
                x: 1,
                y: 2,
                delta: -100
            }
            .encode()
        ),
        Some(Event::Wheel {
            x: 1,
            y: 2,
            delta: -8
        })
    );
    // No notches is not an event.
    assert_eq!(Event::decode(0xa000_1002), None);
}

#[test]
fn hover_follows_visible_surfaces_without_raising_the_window() {
    use nova_abi::pointer::{LEFT, Packet};

    let mut desktop = Desktop::new(desktop::geometry(320, 200, 1)).unwrap();
    let move_to = |desktop: &mut Desktop, x: usize, y: usize, buttons| {
        let (old_x, old_y) = desktop.cursor();
        desktop.pointer(Packet {
            dx: x as i16 - old_x as i16,
            dy: y as i16 - old_y as i16,
            buttons,
            wheel: 0,
        });
        desktop.hovered_surface(1, |_| Some(RASTER_EXTENT))
    };
    // The unraised first window may hover without taking key focus.
    assert_eq!(move_to(&mut desktop, 100, 65, 0), Some((0, (67, 20))));
    assert_eq!(desktop.focus(), Some(1));
    // The second title occludes a pixel of the first client's surface.
    assert_eq!(
        desktop::surface_point(&desktop, 0, 128, 65, 1, RASTER_EXTENT),
        Some((95, 20))
    );
    assert_eq!(move_to(&mut desktop, 128, 65, 0), None);
    assert_eq!(move_to(&mut desktop, 130, 76, 0), Some((1, (1, 4))));
    // A held button uses the drag path, and releasing resumes hover.
    assert_eq!(move_to(&mut desktop, 130, 76, LEFT), None);
    assert_eq!(move_to(&mut desktop, 133, 81, LEFT), None);
    assert_eq!(move_to(&mut desktop, 133, 81, 0), Some((1, (4, 9))));
    assert_eq!(move_to(&mut desktop, 238, 80, 0), None);
}

#[test]
fn a_trail_joins_each_move_with_a_line() {
    use nova_abi::trail::Trail;
    let mut trail = Trail::new();
    trail.press(10, 30);
    trail.extend(40, 30);
    trail.extend(40, 10);
    trail.release(95, 10);
    for x in 10..=40 {
        assert!(trail.contains(x, 30), "{x},30");
    }
    for y in 10..=30 {
        assert!(trail.contains(40, y), "40,{y}");
    }
    for x in 40..=95 {
        assert!(trail.contains(x, 10), "{x},10");
    }
    assert!(!trail.contains(25, 20));
    assert!(!trail.contains(9, 30));
    assert!(!trail.contains(96, 10));
    // A diagonal stroke crosses one pixel per column.
    let mut diagonal = Trail::new();
    diagonal.press(0, 0);
    diagonal.release(5, 5);
    for step in 0..=5 {
        assert!(diagonal.contains(step, step));
    }
    assert!(!diagonal.contains(1, 0) && !diagonal.contains(0, 1));
    // After a release, a move without a press marks only its pixel.
    diagonal.extend(50, 20);
    assert!(diagonal.contains(50, 20) && !diagonal.contains(30, 12));
}

#[test]
fn a_rectangle_frame_fills_and_hits_beyond_the_old_raster() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let extent = Extent::new(200, 60).unwrap();
    let layout = Layout::Commands(extent);
    surface.initialize(layout);
    assert_eq!(surface.initial_layout(), Some(layout));
    let mut canvas = surface.canvas(layout);
    canvas.fill_rect(198, 58, 100, usize::MAX, 0x123456);
    surface.present(canvas);
    let copy = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    assert!(
        surface
            .copy_frame(Layout::Commands(Extent::new(201, 60).unwrap()), &copy)
            .is_none()
    );
    let frame = surface.copy_frame(layout, &copy).unwrap();
    let desktop = Desktop::new(desktop::geometry(1280, 800, 2)).unwrap();
    let body = desktop::body(desktop.window(1).frame, desktop.geometry().title, 2);
    let mut pixels = Pixels {
        width: 1280,
        height: 800,
        data: vec![0; 1280 * 800],
        calls: 0,
    };
    desktop::render_with(
        &mut pixels,
        &desktop,
        Rect::new(0, 0, 1280, 800),
        2,
        first_three([None, Some(Content::Commands(frame, &copy)), None]),
    );
    let point = (body.x + 399, body.y + 119);
    assert_eq!(pixels.at(point.0, point.1), 0x123456);
    assert_eq!(pixels.at(point.0 + 1, point.1), colors::BODY);
    assert_eq!(
        desktop::surface_point(&desktop, 1, point.0, point.1, 2, extent),
        Some((199, 59))
    );
    assert_eq!(
        desktop::surface_point(&desktop, 1, point.0, point.1, 2, RASTER_EXTENT),
        None
    );

    words[surface::PIXELS].store((surface::MAX_COMMANDS + 1) as u32, Ordering::Relaxed);
    assert!(surface.copy_frame(layout, &copy).is_none());
    words[surface::SIZE_WORD].store(4096 << 16 | 40, Ordering::Relaxed);
    assert_eq!(surface.initial_layout(), None);
}

#[test]
fn text_commands_keep_the_preview_font_and_clip_to_the_presented_viewport() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let layout = Layout::Commands(Extent::new(110, 52).unwrap());
    let mut canvas = surface.canvas(layout);
    canvas.text(104, 47, 0x12_34_56, b"AB");
    surface.present(canvas);
    assert_eq!(words[surface::PIXELS].load(Ordering::Relaxed), 1);
    let copy = [const { AtomicU32::new(0) }; surface::PAYLOAD_WORDS];
    let frame = surface.copy_frame(layout, &copy).unwrap();
    let (mut actual, desktop) = render(1280, 800, 2, [None; desktop::WINDOWS]);
    let outer = desktop::body(desktop.window(1).frame, desktop.geometry().title, 2);
    desktop::render_with(
        &mut actual,
        &desktop,
        outer,
        2,
        first_three([None, Some(Content::Commands(frame, &copy)), None]),
    );
    let (x, y) = (outer.x + 104 * 2, outer.y + 47 * 2);
    // A lights the second through fourth columns of its top row.
    assert_eq!(actual.at(x + 2, y), 0x12_34_56);
    assert_eq!(actual.at(outer.x + 110 * 2, y), colors::BODY);
    assert_eq!(actual.at(x + 2, outer.y + 52 * 2), colors::BODY);
}
