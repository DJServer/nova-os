//! Small command-surface widgets. Applications own the geometry and actions.

use crate::{
    desktop::Rect,
    paint::Canvas,
    surface::{Event, SurfaceCanvas},
    terminal::Input,
};

pub const CELL_WIDTH: usize = 6;
pub const GLYPH_HEIGHT: usize = 7;

/// Draw as many complete glyph cells as fit in the given rectangle.
pub fn label(canvas: &mut SurfaceCanvas<'_>, bounds: Rect, color: u32, text: &[u8]) {
    if bounds.height >= GLYPH_HEIGHT {
        let length = text.len().min(bounds.width / CELL_WIDTH);
        canvas.text(bounds.x, bounds.y, color, &text[..length]);
    }
}

/// Map a horizontal click to the nearest insertion position in a glyph row.
pub fn text_column(x: usize, left: usize) -> usize {
    x.saturating_sub(left).saturating_add(CELL_WIDTH / 2) / CELL_WIDTH
}

pub fn caret(canvas: &mut SurfaceCanvas<'_>, x: usize, y: usize, color: u32) {
    canvas.fill_rect(x, y, CELL_WIDTH - 1, 1, color);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ButtonState {
    Disabled,
    Idle,
    Hovered,
    Pressed,
}

pub struct ButtonColors {
    pub disabled_fill: u32,
    pub idle_fill: u32,
    pub hover_fill: u32,
    pub pressed_fill: u32,
    pub text: u32,
    pub disabled_text: u32,
}

pub fn button(
    canvas: &mut SurfaceCanvas<'_>,
    bounds: Rect,
    text: &[u8],
    state: ButtonState,
    colors: &ButtonColors,
) {
    let (fill, ink) = match state {
        ButtonState::Disabled => (colors.disabled_fill, colors.disabled_text),
        ButtonState::Idle => (colors.idle_fill, colors.text),
        ButtonState::Hovered => (colors.hover_fill, colors.text),
        ButtonState::Pressed => (colors.pressed_fill, colors.text),
    };
    canvas.fill_rect(bounds.x, bounds.y, bounds.width, bounds.height, fill);
    label(
        canvas,
        Rect::new(
            bounds.x + 3,
            bounds.y + 2,
            bounds.width.saturating_sub(6),
            bounds.height.saturating_sub(4),
        ),
        ink,
        text,
    );
}

/// Routes a pointer gesture by widget identity. Hit testing supplies only live,
/// enabled controls. Releasing a press on a different control activates neither.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pointer<T> {
    hot: Option<T>,
    held: Option<T>,
}

impl<T> Default for Pointer<T> {
    fn default() -> Self {
        Self {
            hot: None,
            held: None,
        }
    }
}

pub struct PointerUpdate<T> {
    pub activated: Option<T>,
    pub changed: bool,
}

impl<T: Copy + Eq> Pointer<T> {
    pub fn button_state(&self, target: T, enabled: bool) -> ButtonState {
        if !enabled {
            ButtonState::Disabled
        } else if self.hot != Some(target) {
            ButtonState::Idle
        } else if self.held == Some(target) {
            ButtonState::Pressed
        } else {
            ButtonState::Hovered
        }
    }

    pub fn event(
        &mut self,
        event: Event,
        hit: impl FnOnce(usize, usize) -> Option<T>,
    ) -> PointerUpdate<T> {
        let previous = *self;
        let mut activated = None;
        match event {
            Event::Hover { x, y } | Event::Move { x, y } => {
                self.hot = hit(x.into(), y.into());
            }
            Event::Press { x, y } => {
                self.hot = hit(x.into(), y.into());
                self.held = self.hot;
            }
            Event::Release { x, y } => {
                self.hot = hit(x.into(), y.into());
                activated = self.held.take().filter(|target| Some(*target) == self.hot);
            }
            // The compositor ends ungrabbed hover when a press starts.
            // A subsequent captured move or release still belongs to this grab.
            Event::Leave if self.held.is_none() => self.hot = None,
            Event::Focus(false) | Event::Resize(_) => *self = Self::default(),
            _ => {}
        }
        PointerUpdate {
            activated,
            changed: *self != previous,
        }
    }
}

pub struct FieldColors {
    pub fill: u32,
    pub text: u32,
    pub caret: u32,
}

/// A single-line view onto a bounded editable buffer. Scrolls horizontally
/// to keep the caret in view. The caller owns validation and submission.
pub struct TextField<'a> {
    bounds: Rect,
    input: &'a Input,
    first: usize,
    columns: usize,
}

impl<'a> TextField<'a> {
    pub fn new(bounds: Rect, input: &'a Input) -> Self {
        let columns = bounds.width.saturating_sub(4) / CELL_WIDTH;
        let first = (input.caret() + 1).saturating_sub(columns.max(1));
        Self {
            bounds,
            input,
            first,
            columns,
        }
    }

    pub fn position(&self, x: usize) -> usize {
        let column = text_column(x, self.bounds.x + 2).min(self.columns);
        (self.first + column).min(self.input.text().len())
    }

    pub fn paint(&self, canvas: &mut SurfaceCanvas<'_>, focused: bool, colors: &FieldColors) {
        let bounds = self.bounds;
        canvas.fill_rect(bounds.x, bounds.y, bounds.width, bounds.height, colors.fill);
        let text = &self.input.text()[self.first..];
        label(
            canvas,
            Rect::new(
                bounds.x + 2,
                bounds.y + 2,
                self.columns * CELL_WIDTH,
                bounds.height.saturating_sub(4),
            ),
            colors.text,
            text,
        );
        if focused && self.columns != 0 && bounds.height > 10 {
            caret(
                canvas,
                bounds.x + 2 + (self.input.caret() - self.first) * CELL_WIDTH,
                bounds.y + 10,
                colors.caret,
            );
        }
    }
}
