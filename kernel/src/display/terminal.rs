use nova_abi::{
    keyboard::{Key, NavigationKey},
    scrollback::{COLUMNS, MAX_VISIBLE_ROWS, Scrollback},
};

use super::{ACCENT, BACKGROUND, Framebuffer, MUTED, TEXT, draw_text};

const MARGIN: usize = 16;

pub struct ScreenConsole {
    screen: Framebuffer,
    history: Scrollback,
    column: usize,
    row: usize,
    columns: usize,
    rows: usize,
    scale: usize,
    /// A user display server owns the screen. Text still enters the history
    /// and appears when the console resumes.
    suspended: bool,
}

impl ScreenConsole {
    pub fn new(mut screen: Framebuffer) -> Option<Self> {
        let (width, height) = screen.dimensions();
        let scale = if width >= 640 && height >= 400 { 2 } else { 1 };
        let columns = (width.saturating_sub(2 * MARGIN) / (6 * scale)).min(COLUMNS);
        let rows = (height.saturating_sub(2 * MARGIN) / (9 * scale)).min(MAX_VISIBLE_ROWS);
        if columns < 16 || rows < 4 {
            return None;
        }
        screen.fill_rect(0, 0, width, height, BACKGROUND);
        screen.fill_rect(0, 0, width, 4, ACCENT);
        Some(Self {
            screen,
            history: Scrollback::new(rows),
            column: 0,
            row: 0,
            columns,
            rows,
            scale,
            suspended: false,
        })
    }

    pub fn navigate(&mut self, key: Key) {
        let changed = match key {
            Key::PageUp => self.history.page_up(),
            Key::PageDown => self.history.page_down(),
            Key::Navigation(NavigationKey::End | NavigationKey::Delete) | Key::Byte(_) => {
                self.history.end()
            }
            Key::Escape | Key::Navigation(_) => false,
        };
        if changed {
            self.redraw();
        }
    }

    /// Start over on an empty screen.
    #[cfg(feature = "hardware")]
    pub fn clear(&mut self) {
        self.history = Scrollback::new(self.rows);
        (self.column, self.row) = (0, 0);
        self.redraw();
    }

    /// Stop drawing while a user display server owns the screen.
    pub fn suspend(&mut self) {
        self.suspended = true;
    }

    /// Take the screen back and repaint the console.
    pub fn resume(&mut self) {
        self.suspended = false;
        let (width, height) = self.screen.dimensions();
        self.screen.fill_rect(0, 0, width, height, BACKGROUND);
        self.screen.fill_rect(0, 0, width, 4, ACCENT);
        self.redraw();
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.navigate(Key::Navigation(NavigationKey::End));
        for &byte in bytes {
            match byte {
                b'\r' => self.column = 0,
                b'\n' => self.next_line(),
                8 if self.column == 0 && self.row != 0 => {
                    self.row -= 1;
                    self.column = self.columns - 1;
                }
                8 => self.column = self.column.saturating_sub(1),
                b' '..=b'~' => {
                    if self.column == self.columns {
                        self.next_line();
                    }
                    self.history.live_line(self.row)[self.column] = byte;
                    self.draw_cell(byte);
                    self.column += 1;
                }
                _ => {}
            }
        }
    }

    fn draw_cell(&mut self, byte: u8) {
        if self.suspended {
            return;
        }
        let x = MARGIN + self.column * 6 * self.scale;
        let y = MARGIN + self.row * 9 * self.scale;
        self.screen
            .fill_rect(x, y, 6 * self.scale, 9 * self.scale, BACKGROUND);
        draw_text(&mut self.screen, x, y, self.scale, TEXT, &[byte]);
    }

    fn next_line(&mut self) {
        self.column = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
            return;
        }
        self.history.advance();
        self.redraw();
    }

    fn redraw(&mut self) {
        if self.suspended {
            return;
        }
        let height = self.rows * 9 * self.scale;
        self.screen.fill_rect(
            MARGIN,
            MARGIN,
            self.columns * 6 * self.scale,
            height + 7 * self.scale,
            BACKGROUND,
        );
        for (row, line) in self.history.visible().enumerate() {
            draw_text(
                &mut self.screen,
                MARGIN,
                MARGIN + row * 9 * self.scale,
                self.scale,
                TEXT,
                &line[..self.columns],
            );
        }
        if self.history.viewing_history() {
            let label = b"History - End: live";
            draw_text(
                &mut self.screen,
                MARGIN,
                MARGIN + height,
                self.scale,
                MUTED,
                &label[..label.len().min(self.columns)],
            );
        }
    }
}
