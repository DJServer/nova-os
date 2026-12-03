use super::{ACCENT, BACKGROUND, Framebuffer, TEXT, draw_text};

const MARGIN: usize = 16;
const COLUMNS: usize = 100;
const ROWS: usize = 36;

pub struct ScreenConsole {
    screen: Framebuffer,
    viewport: [[u8; COLUMNS]; ROWS],
    column: usize,
    row: usize,
    columns: usize,
    rows: usize,
    scale: usize,
}

impl ScreenConsole {
    pub fn new(mut screen: Framebuffer) -> Option<Self> {
        let (width, height) = screen.dimensions();
        let scale = if width >= 640 && height >= 400 { 2 } else { 1 };
        let columns = (width.saturating_sub(2 * MARGIN) / (6 * scale)).min(COLUMNS);
        let rows = (height.saturating_sub(2 * MARGIN) / (9 * scale)).min(ROWS);
        if columns < 16 || rows < 4 {
            return None;
        }
        screen.fill_rect(0, 0, width, height, BACKGROUND);
        screen.fill_rect(0, 0, width, 4, ACCENT);
        Some(Self {
            screen,
            viewport: [[b' '; COLUMNS]; ROWS],
            column: 0,
            row: 0,
            columns,
            rows,
            scale,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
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
                    self.viewport[self.row][self.column] = byte;
                    self.draw_cell();
                    self.column += 1;
                }
                _ => {}
            }
        }
    }

    fn draw_cell(&mut self) {
        let x = MARGIN + self.column * 6 * self.scale;
        let y = MARGIN + self.row * 9 * self.scale;
        self.screen
            .fill_rect(x, y, 6 * self.scale, 9 * self.scale, BACKGROUND);
        draw_text(
            &mut self.screen,
            x,
            y,
            self.scale,
            TEXT,
            &[self.viewport[self.row][self.column]],
        );
    }

    fn next_line(&mut self) {
        self.column = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
            return;
        }
        self.viewport.copy_within(1..self.rows, 0);
        self.viewport[self.row].fill(b' ');
        self.screen.fill_rect(
            MARGIN,
            MARGIN,
            self.columns * 6 * self.scale,
            self.rows * 9 * self.scale,
            BACKGROUND,
        );
        for (row, line) in self.viewport[..self.rows - 1].iter().enumerate() {
            draw_text(
                &mut self.screen,
                MARGIN,
                MARGIN + row * 9 * self.scale,
                self.scale,
                TEXT,
                &line[..self.columns],
            );
        }
    }
}
