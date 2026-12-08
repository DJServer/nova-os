//! State of the framebuffer desktop prototype: a cursor and two windows.
//!
//! The model keeps the cursor inside the screen, keeps each window's title
//! bar on screen, raises and focuses the window under a left press, drags a
//! window by its title bar, resizes it at the lower-right grip and routes
//! typed bytes to the focused window. Every
//! update returns the screen rectangle that must be redrawn, and [`render`]
//! repaints such a rectangle on any [`Canvas`]. See ADR 0084 and ADR 0085.

use crate::{
    paint::{Canvas, Clip, draw_text},
    pointer::{LEFT, Packet},
    surface::{self, Image},
};

pub const WINDOWS: usize = 2;
/// Bytes of text a window keeps.
pub const TEXT: usize = 24;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && y >= self.y && x - self.x < self.width && y - self.y < self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The smallest rectangle that covers both.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self::new(x, y, right - x, bottom - y)
    }

    /// The overlap of both, or an empty rectangle.
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        if right <= x || bottom <= y {
            return Self::default();
        }
        Self::new(x, y, right - x, bottom - y)
    }
}

/// Sizes the renderer chooses for one screen.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
    /// Height of a window's title bar.
    pub title: usize,
    /// Size of the box that encloses the cursor image.
    pub cursor: (usize, usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub frame: Rect,
    text: [u8; TEXT],
    length: usize,
}

impl Window {
    pub fn text(&self) -> &[u8] {
        &self.text[..self.length]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Drag {
    window: usize,
    action: DragAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DragAction {
    /// Cursor distance from the upper-left corner when the drag began.
    Move { offset: (usize, usize) },
    /// Cursor distance from the lower-right edge when the drag began.
    Resize { inset: (usize, usize) },
}

/// Where a left press landed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Desktop,
    Title(usize),
    Body(usize),
    Resize(usize),
}

/// What a pointer packet did, for diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Press {
        x: usize,
        y: usize,
        target: Target,
    },
    Release {
        x: usize,
        y: usize,
        /// The window a drag moved and its new corner.
        moved: Option<(usize, usize, usize)>,
    },
    Resized {
        window: usize,
        width: usize,
        height: usize,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Update {
    /// The rectangle to redraw; empty when nothing changed on screen.
    pub damage: Rect,
    pub event: Option<Event>,
}

pub struct Desktop {
    geometry: Geometry,
    cursor: (usize, usize),
    windows: [Window; WINDOWS],
    /// Window indices from back to front. The front window has focus.
    order: [usize; WINDOWS],
    drag: Option<Drag>,
    buttons: u8,
}

impl Desktop {
    /// Lay out two overlapping windows and center the cursor. Return `None`
    /// when the screen is too small for the layout.
    pub fn new(geometry: Geometry) -> Option<Self> {
        let Geometry {
            width,
            height,
            title,
            cursor,
        } = geometry;
        let (window_width, window_height) = (width * 3 / 8, height * 3 / 8);
        if window_width < 2 * title
            || window_height <= 2 * title
            || cursor.0 >= width
            || cursor.1 >= height
            || title < 2
        {
            return None;
        }
        let window = |x, y| Window {
            frame: Rect::new(x, y, window_width, window_height),
            text: [0; TEXT],
            length: 0,
        };
        Some(Self {
            geometry,
            cursor: (width / 2, height / 2),
            windows: [
                window(width / 10, height / 6),
                window(width * 2 / 5, height * 3 / 10),
            ],
            order: [0, 1],
            drag: None,
            buttons: 0,
        })
    }

    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    pub fn cursor(&self) -> (usize, usize) {
        self.cursor
    }

    pub fn window(&self, index: usize) -> &Window {
        &self.windows[index]
    }

    /// Window indices from back to front.
    pub fn order(&self) -> [usize; WINDOWS] {
        self.order
    }

    pub fn focus(&self) -> usize {
        self.order[WINDOWS - 1]
    }

    pub fn cursor_box(&self) -> Rect {
        let (width, height) = self.geometry.cursor;
        Rect::new(self.cursor.0, self.cursor.1, width, height)
    }

    /// The title bar of a window.
    pub fn title_bar(&self, index: usize) -> Rect {
        let frame = self.windows[index].frame;
        Rect::new(frame.x, frame.y, frame.width, self.geometry.title)
    }

    /// The lower-right grip, resolved in the same layer as its window.
    pub fn resize_grip(&self, index: usize) -> Rect {
        let frame = self.windows[index].frame;
        let size = self.geometry.title / 2;
        Rect::new(
            frame.x + frame.width - size,
            frame.y + frame.height - size,
            size,
            size,
        )
    }

    /// The front-most window under a point.
    pub fn hit(&self, x: usize, y: usize) -> Target {
        for &index in self.order.iter().rev() {
            if self.title_bar(index).contains(x, y) {
                return Target::Title(index);
            }
            if self.resize_grip(index).contains(x, y) {
                return Target::Resize(index);
            }
            if self.windows[index].frame.contains(x, y) {
                return Target::Body(index);
            }
        }
        Target::Desktop
    }

    /// Return the visible surface under the ungrabbed pointer and its pixel.
    pub fn hovered_surface(&self, scale: usize) -> Option<(usize, (usize, usize))> {
        if self.buttons & LEFT != 0 {
            return None;
        }
        let (x, y) = self.cursor;
        let Target::Body(window) = self.hit(x, y) else {
            return None;
        };
        surface_point(self, window, x, y, scale).map(|point| (window, point))
    }

    /// Apply one pointer packet: move the cursor, then act on a change of the
    /// left button, then report the result of a move or resize.
    pub fn pointer(&mut self, packet: Packet) -> Update {
        let before = self.cursor_box();
        let (width, height) = (self.geometry.width, self.geometry.height);
        self.cursor = (
            offset(self.cursor.0, packet.dx, width - 1),
            offset(self.cursor.1, packet.dy, height - 1),
        );
        let mut damage = before.union(self.cursor_box());
        let (x, y) = self.cursor;
        let pressed = packet.buttons & LEFT != 0 && self.buttons & LEFT == 0;
        let released = packet.buttons & LEFT == 0 && self.buttons & LEFT != 0;
        self.buttons = packet.buttons;
        let mut event = None;
        if let Some(drag) = self.drag {
            damage = damage.union(self.drag_window(drag));
        }
        if pressed {
            let target = self.hit(x, y);
            if let Target::Title(index) | Target::Body(index) | Target::Resize(index) = target {
                if self.focus() != index {
                    self.raise(index);
                    damage = damage.union(self.windows[index].frame);
                    damage = damage.union(self.windows[self.order[0]].frame);
                }
                let frame = self.windows[index].frame;
                let action = match target {
                    Target::Title(_) => Some(DragAction::Move {
                        offset: (x - frame.x, y - frame.y),
                    }),
                    Target::Resize(_) => Some(DragAction::Resize {
                        inset: (frame.x + frame.width - x, frame.y + frame.height - y),
                    }),
                    _ => None,
                };
                self.drag = action.map(|action| Drag {
                    window: index,
                    action,
                });
            }
            event = Some(Event::Press { x, y, target });
        } else if released {
            event = Some(match self.drag.take() {
                Some(drag) => {
                    let frame = self.windows[drag.window].frame;
                    match drag.action {
                        DragAction::Move { .. } => Event::Release {
                            x,
                            y,
                            moved: Some((drag.window, frame.x, frame.y)),
                        },
                        DragAction::Resize { .. } => Event::Resized {
                            window: drag.window,
                            width: frame.width,
                            height: frame.height,
                        },
                    }
                }
                None => Event::Release { x, y, moved: None },
            });
        }
        Update { damage, event }
    }

    /// Append a typed byte to the focused window. Backspace removes the last
    /// byte; other control bytes and bytes past the capacity are ignored.
    pub fn key(&mut self, byte: u8) -> Update {
        let focus = self.focus();
        let window = &mut self.windows[focus];
        let changed = match byte {
            8 | 0x7f if window.length != 0 => {
                window.length -= 1;
                true
            }
            b' '..=b'~' if window.length < TEXT => {
                window.text[window.length] = byte;
                window.length += 1;
                true
            }
            _ => false,
        };
        Update {
            damage: if changed {
                window.frame
            } else {
                Rect::default()
            },
            event: None,
        }
    }

    fn raise(&mut self, index: usize) {
        let position = self
            .order
            .iter()
            .position(|&window| window == index)
            .expect("every window is ordered");
        self.order[position..].rotate_left(1);
    }

    /// Move or resize from the grabbed edge and repaint both affected frames.
    fn drag_window(&mut self, drag: Drag) -> Rect {
        let Geometry {
            width,
            height,
            title,
            ..
        } = self.geometry;
        let frame = &mut self.windows[drag.window].frame;
        let before = *frame;
        let (x, y) = self.cursor;
        match drag.action {
            DragAction::Move { offset } => {
                frame.x = x.saturating_sub(offset.0).min(width - frame.width);
                frame.y = y.saturating_sub(offset.1).min(height - title);
            }
            DragAction::Resize { inset } => {
                let minimum = 2 * title;
                frame.width = (x + inset.0)
                    .saturating_sub(frame.x)
                    .clamp(minimum, width - frame.x);
                // A title drag can place a window partly below the screen.
                // Keep the minimum body height even in that position.
                frame.height = (y + inset.1)
                    .saturating_sub(frame.y)
                    .clamp(minimum, (height - frame.y).max(minimum));
            }
        }
        if *frame == before {
            return Rect::default();
        }
        before.union(*frame)
    }
}

fn offset(position: usize, delta: i16, limit: usize) -> usize {
    position
        .saturating_add_signed(isize::from(delta))
        .min(limit)
}

/// Colors of the desktop, as 0xRRGGBB.
pub mod colors {
    pub const DESK: u32 = 0x20_30_40;
    pub const BORDER: u32 = 0x05_08_0c;
    pub const BODY: u32 = 0xe6_ec_f2;
    pub const FOCUSED: u32 = 0x64_e8_bc;
    pub const UNFOCUSED: u32 = 0xad_be_d2;
    pub const LABEL: u32 = 0x10_18_24;
    pub const CURSOR: u32 = 0xff_ff_ff;
}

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

/// The text scale the console uses for a screen of this size.
pub fn text_scale(width: usize, height: usize) -> usize {
    if width >= 640 && height >= 400 { 2 } else { 1 }
}

/// The desktop's sizes for a screen whose text uses `scale`.
pub fn geometry(width: usize, height: usize, scale: usize) -> Geometry {
    Geometry {
        width,
        height,
        title: 12 * scale,
        cursor: (8 * scale, 12 * scale),
    }
}

/// Repaint `damage`, clipped to the screen: the desktop color, then each
/// window that intersects it from back to front, then the cursor.
pub fn render(canvas: &mut (impl Canvas + ?Sized), desktop: &Desktop, damage: Rect, scale: usize) {
    render_with(canvas, desktop, damage, scale, [None; WINDOWS]);
}

/// The surface pixel under screen point `x`, `y` in `window`'s body, where
/// [`render_with`] draws its surface. Return `None` outside the part of the
/// body the surface covers.
pub fn surface_point(
    desktop: &Desktop,
    window: usize,
    x: usize,
    y: usize,
    scale: usize,
) -> Option<(usize, usize)> {
    let (left, top, columns, rows) = surface_area(desktop, window, scale)?;
    let (column, row) = (x.checked_sub(left)? / scale, y.checked_sub(top)? / scale);
    (column < columns && row < rows).then_some((column, row))
}

/// Like [`surface_point`], but clamp a point off the surface to the nearest
/// pixel of the part the body shows. Return `None` only when the body shows
/// no pixel.
pub fn surface_clamp(
    desktop: &Desktop,
    window: usize,
    x: usize,
    y: usize,
    scale: usize,
) -> Option<(usize, usize)> {
    let (left, top, columns, rows) = surface_area(desktop, window, scale)?;
    Some((
        (x.saturating_sub(left) / scale).min(columns - 1),
        (y.saturating_sub(top) / scale).min(rows - 1),
    ))
}

/// The screen corner of `window`'s surface and the columns and rows of it
/// that the body shows, at least one each.
fn surface_area(
    desktop: &Desktop,
    window: usize,
    scale: usize,
) -> Option<(usize, usize, usize, usize)> {
    let frame = desktop.window(window).frame;
    let title = desktop.geometry().title;
    let width = frame.width.checked_sub(2 * scale)?;
    let height = frame.height.checked_sub(title + scale)?;
    let columns = width.checked_div(scale)?.min(surface::WIDTH);
    let rows = (height / scale).min(surface::HEIGHT);
    (columns != 0 && rows != 0).then_some((frame.x + scale, frame.y + title, columns, rows))
}

/// A press on a client surface, which holds the pointer for that surface
/// until the button is released. The holder receives each new surface pixel
/// under the cursor, clamped to the surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceGrab {
    window: usize,
    last: (usize, usize),
}

impl SurfaceGrab {
    /// Start a grab with a press at screen point `x`, `y`. Return the grab
    /// and the pressed pixel, or `None` when the point is off the surface.
    pub fn press(
        desktop: &Desktop,
        window: usize,
        x: usize,
        y: usize,
        scale: usize,
    ) -> Option<(Self, (usize, usize))> {
        let last = surface_point(desktop, window, x, y, scale)?;
        Some((Self { window, last }, last))
    }

    pub fn window(&self) -> usize {
        self.window
    }

    /// The pixel under the cursor at screen point `x`, `y`, when it differs
    /// from the last one the holder received.
    pub fn motion(
        &mut self,
        desktop: &Desktop,
        x: usize,
        y: usize,
        scale: usize,
    ) -> Option<(usize, usize)> {
        let point = surface_clamp(desktop, self.window, x, y, scale)?;
        (point != self.last).then(|| {
            self.last = point;
            point
        })
    }

    /// End the grab at screen point `x`, `y` and return the release pixel.
    pub fn release(self, desktop: &Desktop, x: usize, y: usize, scale: usize) -> (usize, usize) {
        surface_clamp(desktop, self.window, x, y, scale).unwrap_or(self.last)
    }
}

/// Like [`render`], but show a client surface in the body of each window
/// that has one, scaled like the text, instead of the window's own text.
pub fn render_with(
    canvas: &mut (impl Canvas + ?Sized),
    desktop: &Desktop,
    damage: Rect,
    scale: usize,
    surfaces: [Option<&dyn Image>; WINDOWS],
) {
    let Geometry { width, height, .. } = desktop.geometry();
    let area = damage.intersect(Rect::new(0, 0, width, height));
    if area.is_empty() {
        return;
    }
    let mut canvas = Clip::new(canvas, area);
    canvas.fill_rect(area.x, area.y, area.width, area.height, colors::DESK);
    for index in desktop.order() {
        if !desktop.window(index).frame.intersect(area).is_empty() {
            render_window(&mut canvas, desktop, index, scale, surfaces[index]);
        }
    }
    let (x, y) = desktop.cursor();
    for (row, cells) in CURSOR.iter().enumerate() {
        for (column, cell) in cells.iter().enumerate() {
            let color = match cell {
                b'#' => colors::BORDER,
                b'o' => colors::CURSOR,
                _ => continue,
            };
            canvas.fill_rect(x + column * scale, y + row * scale, scale, scale, color);
        }
    }
}

fn render_window(
    canvas: &mut impl Canvas,
    desktop: &Desktop,
    index: usize,
    scale: usize,
    surface: Option<&dyn Image>,
) {
    let window = desktop.window(index);
    let Rect {
        x,
        y,
        width,
        height,
    } = window.frame;
    let title = desktop.geometry().title;
    let border = scale;
    canvas.fill_rect(x, y, width, height, colors::BORDER);
    let color = if desktop.focus() == index {
        colors::FOCUSED
    } else {
        colors::UNFOCUSED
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
        colors::BODY,
    );
    let inset = 4 * scale;
    let columns = (width - 2 * inset) / (6 * scale);
    let label = [b'W', b'I', b'N', b'D', b'O', b'W', b' ', b'1' + index as u8];
    draw_text(
        canvas,
        x + inset,
        y + (title - 7 * scale).div_ceil(2),
        scale,
        colors::LABEL,
        &label[..label.len().min(columns)],
    );
    let body = Rect::new(
        x + border,
        y + title,
        width - 2 * border,
        height - title - border,
    );
    if let Some(image) = surface {
        render_image(&mut Clip::new(canvas, body), image, body.x, body.y, scale);
    } else {
        let text = window.text();
        draw_text(
            &mut Clip::new(canvas, body),
            x + inset,
            y + title + inset,
            scale,
            colors::LABEL,
            &text[..text.len().min(columns)],
        );
    }
    let grip = desktop.resize_grip(index);
    canvas.fill_rect(grip.x, grip.y, grip.width, grip.height, colors::UNFOCUSED);
    for (column, row) in [(2, 4), (3, 3), (4, 2), (4, 4)] {
        canvas.fill_rect(
            grip.x + column * scale,
            grip.y + row * scale,
            scale,
            scale,
            colors::LABEL,
        );
    }
}

/// Draw a surface with its corner at `left`, `top`, merging runs of equal
/// pixels in each row into one rectangle.
fn render_image(
    canvas: &mut impl Canvas,
    image: &dyn Image,
    left: usize,
    top: usize,
    scale: usize,
) {
    for y in 0..surface::HEIGHT {
        let mut start = 0;
        while start < surface::WIDTH {
            let color = image.pixel(start, y);
            let mut end = start + 1;
            while end < surface::WIDTH && image.pixel(end, y) == color {
                end += 1;
            }
            canvas.fill_rect(
                left + start * scale,
                top + y * scale,
                (end - start) * scale,
                scale,
                color,
            );
            start = end;
        }
    }
}
