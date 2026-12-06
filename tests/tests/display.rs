use nova_abi::{
    desktop::{self, Desktop, Rect, colors},
    display::{DISPLAY_BASE, ESCAPE, InputEvent},
    framebuffer::Layout,
    paint::{Canvas, Clip},
    pointer::{LEFT, MIDDLE, Packet},
};

#[test]
fn input_events_round_trip_through_one_register() {
    for event in [
        InputEvent::Key(b'a'),
        InputEvent::Key(ESCAPE),
        InputEvent::Key(8),
        InputEvent::Pointer(Packet {
            dx: -255,
            dy: 127,
            buttons: LEFT | MIDDLE,
        }),
        InputEvent::Pointer(Packet::default()),
    ] {
        assert_eq!(InputEvent::decode(event.encode()), Some(event));
    }
    assert_eq!(InputEvent::Key(b'a').encode(), 1 << 56 | 0x61);
    assert_eq!(
        InputEvent::Pointer(Packet {
            dx: -1,
            dy: 2,
            buttons: LEFT
        })
        .encode(),
        2 << 56 | 1 << 32 | 2 << 16 | 0xffff
    );
    // Unknown kinds and stray bits are rejected.
    for word in [0, 3 << 56, 1 << 56 | 1 << 8, 2 << 56 | 1 << 40, u64::MAX] {
        assert_eq!(InputEvent::decode(word), None, "{word:#x}");
    }
}

#[test]
fn layouts_round_trip_through_their_description() {
    let layout = Layout::rgb32(1280, 800, 5120, [16, 8, 0]).unwrap();
    let description = layout.describe().unwrap();
    assert_eq!(
        description,
        1280 | 800 << 16 | 1280 << 32 | (2 | 1 << 2) << 48
    );
    let copy = Layout::from_description(description).unwrap();
    assert_eq!((copy.width(), copy.height()), (1280, 800));
    assert_eq!(copy.pixel_offset(1, 1), layout.pixel_offset(1, 1));
    assert_eq!(copy.encode(0x12_34_56), layout.encode(0x12_34_56));

    let swapped = Layout::rgb32(640, 480, 2600, [0, 8, 16]).unwrap();
    let copy = Layout::from_description(swapped.describe().unwrap()).unwrap();
    assert_eq!(copy.encode(0x12_34_56), 0x56_34_12);
    assert_eq!(copy.pixel_offset(0, 1), Some(2600));

    // A width past 16 bits does not fit, and bad descriptions are refused.
    assert_eq!(
        Layout::rgb32(70_000, 100, 280_000, [16, 8, 0])
            .unwrap()
            .describe(),
        None
    );
    assert!(Layout::from_description(description | 1 << 60).is_none());
    assert!(Layout::from_description(0).is_none());
    // Two channels may not share a shift.
    assert!(Layout::from_description(640 | 480 << 16 | 640 << 32).is_none());
    assert_eq!(DISPLAY_BASE, 0x80_0000_0000);
}

struct Pixels {
    width: usize,
    height: usize,
    data: Vec<u32>,
}

impl Pixels {
    fn new(width: usize, height: usize, fill: u32) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width * height],
        }
    }

    fn at(&self, x: usize, y: usize) -> u32 {
        self.data[y * self.width + x]
    }
}

impl Canvas for Pixels {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        for row in y..(y + height).min(self.height) {
            for column in x..(x + width).min(self.width) {
                self.data[row * self.width + column] = rgb;
            }
        }
    }
}

const SENTINEL: u32 = 0x01_02_03;

fn screen() -> (Pixels, Desktop) {
    let desktop = Desktop::new(desktop::geometry(320, 200, 1)).unwrap();
    (Pixels::new(320, 200, SENTINEL), desktop)
}

#[test]
fn render_paints_desktop_windows_and_cursor() {
    let (mut pixels, desktop) = screen();
    desktop::render(&mut pixels, &desktop, Rect::new(0, 0, 320, 200), 1);
    let first = desktop.window(0).frame;
    let second = desktop.window(1).frame;
    assert_eq!(pixels.at(0, 0), colors::DESK);
    assert_eq!(pixels.at(first.x, first.y), colors::BORDER);
    assert_eq!(
        pixels.at(first.x + first.width - 2, first.y + 1),
        colors::UNFOCUSED
    );
    assert_eq!(
        pixels.at(second.x + second.width - 2, second.y + 1),
        colors::FOCUSED
    );
    assert_eq!(pixels.at(second.x + 2, second.y + 20), colors::BODY);
    // The overlap shows the front window's title bar.
    assert_eq!(
        pixels.at(second.x + second.width / 2, second.y + 1),
        colors::FOCUSED
    );
    let (x, y) = desktop.cursor();
    assert_eq!(pixels.at(x, y), colors::BORDER);
    assert_eq!(pixels.at(x + 1, y + 3), colors::CURSOR);
    assert!(!pixels.data.contains(&SENTINEL));
}

#[test]
fn render_touches_only_the_damage() {
    let (mut pixels, desktop) = screen();
    let damage = Rect::new(10, 10, 30, 20);
    desktop::render(&mut pixels, &desktop, damage, 1);
    for y in 0..200 {
        for x in 0..320 {
            let painted = pixels.at(x, y) != SENTINEL;
            assert_eq!(painted, damage.contains(x, y), "{x},{y}");
        }
    }
    // Damage past the screen edge is clipped.
    desktop::render(&mut pixels, &desktop, Rect::new(300, 190, 100, 100), 1);
    assert_eq!(pixels.at(319, 199), colors::DESK);
}

#[test]
fn clip_limits_drawing_to_its_area() {
    let mut pixels = Pixels::new(8, 8, 0);
    let mut clip = Clip::new(&mut pixels, Rect::new(2, 2, 3, 3));
    clip.fill_rect(0, 0, 8, 8, 7);
    clip.fill_rect(6, 6, 2, 2, 9);
    let painted: Vec<_> = (0..64).filter(|&index| pixels.data[index] != 0).collect();
    assert_eq!(painted, [18, 19, 20, 26, 27, 28, 34, 35, 36]);
}
