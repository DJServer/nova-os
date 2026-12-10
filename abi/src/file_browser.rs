//! Geometry and list selection for the Files application.

use crate::{desktop::Rect, surface::Extent, widgets::CELL_WIDTH};

pub const PADDING: usize = 4;
pub const ROW_HEIGHT: usize = 11;
const BUTTON_HEIGHT: usize = 12;
const GAP: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Up,
    Open,
    NewFile,
    NewFolder,
    Rename,
    Delete,
}

pub const ACTIONS: [Action; 6] = [
    Action::Up,
    Action::Open,
    Action::NewFile,
    Action::NewFolder,
    Action::Rename,
    Action::Delete,
];

impl Action {
    pub fn label(self) -> &'static [u8] {
        match self {
            Self::Up => b"UP",
            Self::Open => b"OPEN",
            Self::NewFile => b"NEW FILE",
            Self::NewFolder => b"NEW FOLDER",
            Self::Rename => b"RENAME",
            Self::Delete => b"DELETE",
        }
    }
}

pub struct Layout {
    buttons: [Rect; ACTIONS.len()],
    pub back: Rect,
    /// Edit, beside Back in a file preview.
    pub edit: Rect,
    /// Save and Close in the text editor, in place of Back and Edit.
    pub save_text: Rect,
    pub close_text: Rect,
    pub list: Rect,
    pub footer: Rect,
    pub field: Rect,
    pub save: Rect,
    pub cancel: Rect,
}

impl Layout {
    pub fn new(extent: Extent) -> Self {
        let (width, height) = extent.size();
        let interior = width.saturating_sub(2 * PADDING);
        let mut x = PADDING;
        let mut y = 16;
        let buttons = ACTIONS.map(|action| {
            let width = (action.label().len() * CELL_WIDTH + 7).min(interior);
            if x != PADDING && x + width > PADDING + interior {
                x = PADDING;
                y += BUTTON_HEIGHT + GAP;
            }
            let rect = Rect::new(x, y, width, BUTTON_HEIGHT);
            x += width + GAP;
            rect
        });
        let list_y = y + BUTTON_HEIGHT + GAP;
        let bottom = height.saturating_sub(13);
        let save_width = interior.saturating_sub(GAP).min(32);
        let cancel_width = interior.saturating_sub(save_width + GAP).min(44);
        let (save, cancel) = if cancel_width < 43 {
            (
                Rect::new(PADDING, 43, interior.min(32), BUTTON_HEIGHT),
                Rect::new(PADDING, 58, interior.min(44), BUTTON_HEIGHT),
            )
        } else {
            (
                Rect::new(PADDING, 43, save_width, BUTTON_HEIGHT),
                Rect::new(PADDING + save_width + GAP, 43, cancel_width, BUTTON_HEIGHT),
            )
        };
        let toolbar = |x: usize, label: usize| {
            let width = (label * CELL_WIDTH + 7).min((PADDING + interior).saturating_sub(x));
            Rect::new(x, 16, width, BUTTON_HEIGHT)
        };
        let back = toolbar(PADDING, 4);
        let save_text = back;
        Self {
            buttons,
            back,
            edit: toolbar(back.x + back.width + GAP, 4),
            save_text,
            close_text: toolbar(save_text.x + save_text.width + GAP, 5),
            list: Rect::new(PADDING, list_y, interior, bottom.saturating_sub(list_y)),
            footer: Rect::new(PADDING, bottom, interior, height.saturating_sub(bottom)),
            field: Rect::new(PADDING, 28, interior, 13),
            save,
            cancel,
        }
    }

    pub fn button(&self, action: Action) -> Rect {
        self.buttons[ACTIONS
            .iter()
            .position(|&item| item == action)
            .expect("known toolbar action")]
    }

    pub fn rows(&self) -> usize {
        self.list.height / ROW_HEIGHT
    }

    /// Text columns that fit the list area.
    pub fn columns(&self) -> usize {
        self.list.width / CELL_WIDTH
    }

    /// The text cell under a point in the list area, rounding to the nearer
    /// caret position between characters.
    pub fn cell_at(&self, x: usize, y: usize) -> Option<(usize, usize)> {
        let row = self.row_at(x, y)?;
        Some((row, (x - self.list.x + CELL_WIDTH / 2) / CELL_WIDTH))
    }

    pub fn row_at(&self, x: usize, y: usize) -> Option<usize> {
        if !self.list.contains(x, y) {
            return None;
        }
        let row = (y - self.list.y) / ROW_HEIGHT;
        (row < self.rows()).then_some(row)
    }
}

#[derive(Default)]
pub struct Selection {
    pub index: Option<usize>,
    pub first: usize,
}

impl Selection {
    pub fn choose(&mut self, index: usize, count: usize, rows: usize) {
        self.index = count.checked_sub(1).map(|last| index.min(last));
        self.reveal(count, rows);
    }

    pub fn reveal(&mut self, count: usize, rows: usize) {
        if let Some(index) = self.index {
            let rows = rows.max(1);
            self.first = self.first.clamp((index + 1).saturating_sub(rows), index);
            self.first = self.first.min(count.saturating_sub(rows));
        } else {
            self.first = 0;
        }
    }

    pub fn visible_index(&self, row: usize, count: usize) -> Option<usize> {
        let index = self.first.checked_add(row)?;
        (index < count).then_some(index)
    }
}
