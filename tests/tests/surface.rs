use std::sync::atomic::{AtomicU32, Ordering};

use nova_abi::{
    desktop::{self, Desktop, Rect, colors},
    paint::{Canvas, draw_text},
    surface::{
        self, ACKNOWLEDGED, HEIGHT, Image, KEY_HEAD, KEY_TAIL, KEYS, PRESENTED, Surface, WIDTH,
        WORDS,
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
    let surface = Surface::new(&words).unwrap();
    assert_eq!(surface.pixels().len(), WIDTH * HEIGHT);
    assert!(WORDS * 4 <= surface::PAGES as usize * 4096);
}

#[test]
fn presentation_waits_for_the_acknowledgement() {
    let words = words();
    let client = Surface::new(&words).unwrap();
    let server = Surface::new(&words).unwrap();
    assert!(client.may_draw());
    assert_eq!(server.presented(), 0);
    assert_eq!(client.present(), 1);
    assert!(!client.may_draw());
    assert_eq!(server.presented(), 1);
    server.acknowledge(1);
    assert!(client.may_draw());
    assert_eq!(client.present(), 2);
    assert_eq!(words[PRESENTED].load(Ordering::Relaxed), 2);
    assert_eq!(words[ACKNOWLEDGED].load(Ordering::Relaxed), 1);
    // Frame numbers wrap.
    words[PRESENTED].store(u32::MAX, Ordering::Relaxed);
    assert_eq!(client.present(), 0);
}

#[test]
fn keys_pass_in_order_and_a_full_ring_drops_them() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    assert_eq!(surface.next_key(), None);
    for byte in 0..KEYS as u8 {
        assert!(surface.send_key(b'a' + byte));
    }
    assert!(!surface.send_key(b'!'));
    assert_eq!(surface.next_key(), Some(b'a'));
    assert!(surface.send_key(b'!'));
    for byte in 1..KEYS as u8 {
        assert_eq!(surface.next_key(), Some(b'a' + byte));
    }
    assert_eq!(surface.next_key(), Some(b'!'));
    assert_eq!(surface.next_key(), None);
    assert_eq!(words[KEY_HEAD].load(Ordering::Relaxed), KEYS as u32 + 1);
    assert_eq!(words[KEY_TAIL].load(Ordering::Relaxed), KEYS as u32 + 1);

    // Counters wrap, and a tail ahead of the head only looks full.
    assert!(surface::ring_has_room(3, u32::MAX - 2));
    assert!(!surface::ring_has_room(13, u32::MAX - 2));
    assert!(!surface::ring_has_room(0, 1));
    words[KEY_HEAD].store(u32::MAX, Ordering::Relaxed);
    words[KEY_TAIL].store(u32::MAX, Ordering::Relaxed);
    assert!(surface.send_key(b'x'));
    assert!(surface.send_key(b'y'));
    assert_eq!(surface.next_key(), Some(b'x'));
    assert_eq!(surface.next_key(), Some(b'y'));
    words[KEY_TAIL].store(5, Ordering::Relaxed);
    words[KEY_HEAD].store(1, Ordering::Relaxed);
    assert!(!surface.send_key(b'z'));
}

#[test]
fn the_surface_canvas_clips_to_the_surface() {
    let words = words();
    let surface = Surface::new(&words).unwrap();
    let mut canvas = surface.canvas();
    canvas.fill_rect(WIDTH - 2, HEIGHT - 1, 10, 10, 7);
    canvas.fill_rect(WIDTH, 0, 4, 4, 9);
    canvas.fill_rect(usize::MAX, usize::MAX, 4, 4, 9);
    draw_text(&mut canvas, WIDTH - 3, 0, 1, 5, b"W");
    let pixels: Vec<u32> = surface
        .pixels()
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

fn render(
    width: usize,
    height: usize,
    scale: usize,
    surfaces: [Option<&dyn Image>; 2],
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
        surfaces,
    );
    (pixels, desktop)
}

#[test]
fn render_with_shows_a_surface_in_its_window_body() {
    let image = pattern();
    let (pixels, desktop) = render(1280, 800, 2, [None, Some(&image)]);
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
    let (plain, _) = render(1280, 800, 2, [None, None]);
    assert_eq!(pixels.calls, plain.calls + 3 * HEIGHT);
}

#[test]
fn render_with_clips_a_surface_to_its_window() {
    let image = [0x22; WIDTH * HEIGHT];
    let (pixels, desktop) = render(320, 200, 2, [Some(&image), Some(&image)]);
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
