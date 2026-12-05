//! Software renderer for the desktop prototype. It repaints only the damaged
//! rectangle that the model reports: the desktop, then the windows from back
//! to front, then the cursor. See ADR 0084.

use nova_abi::desktop::{Desktop, Geometry, Rect};

use super::{ACCENT, BACKGROUND, Canvas, Framebuffer, MUTED, draw_text};

const DESK: u32 = 0x20_30_40;
const BORDER: u32 = 0x05_08_0c;
const BODY: u32 = 0xe6_ec_f2;
const WHITE: u32 = 0xff_ff_ff;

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

/// The desktop's sizes for a screen whose text uses `scale`.
pub fn geometry(width: usize, height: usize, scale: usize) -> Geometry {
    Geometry {
        width,
        height,
        title: 12 * scale,
        cursor: (8 * scale, 12 * scale),
    }
}

/// A framebuffer that ignores drawing outside one rectangle.
struct Clip<'a> {
    screen: &'a mut Framebuffer,
    area: Rect,
}

impl Canvas for Clip<'_> {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let visible = Rect::new(x, y, width, height).intersect(self.area);
        if !visible.is_empty() {
            self.screen
                .fill_rect(visible.x, visible.y, visible.width, visible.height, rgb);
        }
    }
}

pub struct DesktopScreen<'a> {
    screen: &'a mut Framebuffer,
    scale: usize,
}

impl<'a> DesktopScreen<'a> {
    pub fn new(screen: &'a mut Framebuffer, scale: usize) -> Self {
        Self { screen, scale }
    }

    /// Repaint `damage`, clipped to the screen.
    pub fn draw(&mut self, desktop: &Desktop, damage: Rect) {
        let Geometry { width, height, .. } = desktop.geometry();
        let area = damage.intersect(Rect::new(0, 0, width, height));
        if area.is_empty() {
            return;
        }
        let scale = self.scale;
        let mut canvas = Clip {
            screen: self.screen,
            area,
        };
        canvas.fill_rect(area.x, area.y, area.width, area.height, DESK);
        for index in desktop.order() {
            if !desktop.window(index).frame.intersect(area).is_empty() {
                draw_window(&mut canvas, desktop, index, scale);
            }
        }
        let (x, y) = desktop.cursor();
        for (row, cells) in CURSOR.iter().enumerate() {
            for (column, cell) in cells.iter().enumerate() {
                let color = match cell {
                    b'#' => BORDER,
                    b'o' => WHITE,
                    _ => continue,
                };
                canvas.fill_rect(x + column * scale, y + row * scale, scale, scale, color);
            }
        }
    }
}

fn draw_window(canvas: &mut Clip<'_>, desktop: &Desktop, index: usize, scale: usize) {
    let window = desktop.window(index);
    let Rect {
        x,
        y,
        width,
        height,
    } = window.frame;
    let title = desktop.geometry().title;
    let border = scale;
    canvas.fill_rect(x, y, width, height, BORDER);
    let color = if desktop.focus() == index {
        ACCENT
    } else {
        MUTED
    };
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
        BODY,
    );
    let inset = 4 * scale;
    let columns = (width - 2 * inset) / (6 * scale);
    let label = [b'W', b'I', b'N', b'D', b'O', b'W', b' ', b'1' + index as u8];
    draw_text(
        canvas,
        x + inset,
        y + (title - 7 * scale).div_ceil(2),
        scale,
        BACKGROUND,
        &label[..label.len().min(columns)],
    );
    let text = window.text();
    draw_text(
        canvas,
        x + inset,
        y + title + inset,
        scale,
        BACKGROUND,
        &text[..text.len().min(columns)],
    );
}
