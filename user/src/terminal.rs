//! The Desktop's read-only VFS command window.

use alloc::vec::Vec;
use core::fmt::{self, Write};
use nova_abi::{
    desktop::Rect,
    keyboard::NavigationKey,
    paint::Canvas,
    surface::{Event, Extent, MAX_COMMANDS, RASTER_EXTENT, SurfaceCanvas},
    terminal::{COLUMNS, Input, LINE_BYTES, Transcript},
    vfs::AbsolutePath,
    widgets::{self, CELL_WIDTH, GLYPH_HEIGHT},
};
use nova_user::{
    vfs::{Error, Handle, MAX_NAME, MAX_READ, READ, TRAVERSE},
    window::{self, Application},
};

const BACKGROUND: u32 = 0x10_18_24;
const TEXT: u32 = 0xe6_ec_f2;
const PROMPT_COLOR: u32 = 0x64_e8_bc;
const PROMPT: &[u8] = b"nova> ";
const PADDING: usize = 4;
const CELL_HEIGHT: usize = 9;
const MAX_ROWS: usize = 42;
const HISTORY_BYTES: usize = 4096;
const MAX_OUTPUT_BYTES: usize = 4096;
const _: () = assert!(MAX_ROWS * (COLUMNS.div_ceil(4) + 1) + 2 <= MAX_COMMANDS);

#[inline(never)]
pub fn run() -> u64 {
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(HISTORY_BYTES).is_err() {
        return 1;
    }
    bytes.resize(HISTORY_BYTES, 0);
    let mut transcript = Transcript::new(&mut bytes);
    transcript.write(b"Type help for commands.\n");
    window::run(&mut Terminal {
        transcript,
        input: Input::default(),
        cwd: AbsolutePath::default(),
        extent: RASTER_EXTENT,
        back: 0,
        focused: false,
    })
}

struct Terminal<'a> {
    transcript: Transcript<'a>,
    input: Input,
    cwd: AbsolutePath,
    extent: Extent,
    back: usize,
    focused: bool,
}

impl Write for Terminal<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.transcript.write(text.as_bytes());
        Ok(())
    }
}

impl Terminal<'_> {
    fn submit(&mut self) {
        let mut command = [0; LINE_BYTES];
        let bytes = &mut command[..self.input.text().len()];
        bytes.copy_from_slice(self.input.text());
        let line = core::str::from_utf8(bytes).expect("the input is ASCII");
        self.transcript.write(PROMPT);
        self.transcript.write(bytes);
        self.transcript.write(b"\n");
        self.input.clear();
        self.back = 0;
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let (name, argument) = line.split_once(' ').unwrap_or((line, ""));
        if let Err(error) = self.execute(name, argument.trim_start()) {
            let _ = writeln!(self, "{error:?}");
        }
    }

    #[inline(never)]
    fn execute(&mut self, name: &str, argument: &str) -> Result<(), Error> {
        match (name, argument) {
            ("help", "") => self
                .transcript
                .write(b"help  clear  echo TEXT\npwd  cd PATH  ls [PATH]  cat PATH\n"),
            ("clear", "") => self.transcript.clear(),
            ("echo", text) => {
                self.transcript.write(text.as_bytes());
                self.transcript.write(b"\n");
            }
            ("pwd", "") => {
                self.transcript.write(self.cwd.text().as_bytes());
                self.transcript.write(b"\n");
            }
            ("cd", "") | ("cat", "") => self.transcript.write(b"Path required.\n"),
            ("cd", path) => {
                let path = self.resolve(path)?;
                Handle::open(path.text(), TRAVERSE)?;
                self.cwd = path;
            }
            ("ls", path) => {
                let path = self.resolve(path)?;
                self.list(path.text())?;
            }
            ("cat", path) => {
                let path = self.resolve(path)?;
                self.read(path.text())?;
            }
            _ => self.transcript.write(b"Unknown command. Type help.\n"),
        }
        Ok(())
    }

    fn resolve(&self, path: &str) -> Result<AbsolutePath, Error> {
        self.cwd.resolve(path).ok_or(Error::InvalidPath)
    }

    #[inline(never)]
    fn list(&mut self, path: &str) -> Result<(), Error> {
        let mut directory = Handle::open(path, TRAVERSE)?;
        let mut name = [0; MAX_NAME];
        for _ in 0..64 {
            let Some(entry) = directory.next(&mut name)? else {
                return Ok(());
            };
            self.transcript.write(entry.as_bytes());
            self.transcript.write(b"\n");
        }
        if directory.next(&mut name)?.is_some() {
            self.transcript.write(b"[more entries]\n");
        }
        Ok(())
    }

    #[inline(never)]
    fn read(&mut self, path: &str) -> Result<(), Error> {
        let mut file = Handle::open(path, READ)?;
        let mut bytes = [0; MAX_READ];
        let mut remaining = MAX_OUTPUT_BYTES;
        let mut last = b'\n';
        while remaining > 0 {
            let block = &mut bytes[..remaining.min(MAX_READ)];
            let count = file.read(block)?;
            if count == 0 {
                break;
            }
            last = block[count - 1];
            self.transcript.write(&block[..count]);
            remaining -= count;
        }
        if last != b'\n' {
            self.transcript.write(b"\n");
        }
        if remaining == 0 && file.read(&mut bytes[..1])? != 0 {
            self.transcript.write(b"[more output]\n");
        }
        Ok(())
    }

    fn grid(&self) -> Grid {
        let (width, height) = self.extent.size();
        let columns = (width.saturating_sub(2 * PADDING) / CELL_WIDTH).clamp(1, COLUMNS);
        let rows = (height.saturating_sub(2 * PADDING) / CELL_HEIGHT).min(MAX_ROWS);
        let caret = PROMPT.len() + self.input.caret();
        let cells = (PROMPT.len() + self.input.text().len()).max(caret + 1);
        let input_rows = cells.div_ceil(columns).min(rows);
        Grid {
            columns,
            output_rows: rows - input_rows,
            input_rows,
            first_input_row: (caret / columns + 1).saturating_sub(input_rows),
            caret,
        }
    }

    fn scroll(&mut self, older: bool) -> bool {
        let grid = self.grid();
        let maximum = self
            .transcript
            .rows(grid.columns)
            .count()
            .saturating_sub(grid.output_rows);
        let next = if older {
            self.back.saturating_add(1).min(maximum)
        } else {
            self.back.saturating_sub(1)
        };
        core::mem::replace(&mut self.back, next) != next
    }

    fn visible_output(&self, grid: &Grid) -> (usize, usize) {
        let total = self.transcript.rows(grid.columns).count();
        let first = total.saturating_sub(grid.output_rows + self.back);
        (first, (total - first).min(grid.output_rows))
    }

    fn click_input(&mut self, x: usize, y: usize) -> bool {
        let grid = self.grid();
        let (_, output_rows) = self.visible_output(&grid);
        let Some(row) = y.checked_sub(PADDING + output_rows * CELL_HEIGHT) else {
            return false;
        };
        let row = row / CELL_HEIGHT;
        if row >= grid.input_rows {
            return false;
        }
        let column = widgets::text_column(x, PADDING).min(grid.columns - 1);
        let position = (grid.first_input_row + row) * grid.columns + column;
        self.input
            .place_caret(position.saturating_sub(PROMPT.len()))
    }
}

struct Grid {
    columns: usize,
    output_rows: usize,
    input_rows: usize,
    first_input_row: usize,
    caret: usize,
}

impl Application for Terminal<'_> {
    fn event(&mut self, event: Event) -> bool {
        let changed = match event {
            Event::Key(b'\r' | b'\n') => {
                self.submit();
                true
            }
            Event::Key(byte) => self.input.key(byte),
            Event::Navigation(NavigationKey::Up) => return self.scroll(true),
            Event::Navigation(NavigationKey::Down) => return self.scroll(false),
            Event::Navigation(key) => self.input.navigate(key),
            Event::Press { x, y } => return self.click_input(x.into(), y.into()),
            Event::Focus(focused) => {
                return core::mem::replace(&mut self.focused, focused) != focused;
            }
            _ => return false,
        };
        changed | (core::mem::take(&mut self.back) != 0)
    }

    fn resize(&mut self, extent: Extent) {
        self.extent = extent;
        self.back = 0;
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let (width, height) = self.extent.size();
        canvas.fill_rect(0, 0, width, height, BACKGROUND);
        let grid = self.grid();
        let (first, output_rows) = self.visible_output(&grid);
        for (row, line) in self
            .transcript
            .rows(grid.columns)
            .skip(first)
            .take(output_rows)
            .enumerate()
        {
            let bounds = Rect::new(
                PADDING,
                PADDING + row * CELL_HEIGHT,
                grid.columns * CELL_WIDTH,
                GLYPH_HEIGHT,
            );
            widgets::label(canvas, bounds, TEXT, line.text());
        }
        let mut input = [b' '; PROMPT.len() + LINE_BYTES];
        input[..PROMPT.len()].copy_from_slice(PROMPT);
        let end = PROMPT.len() + self.input.text().len();
        input[PROMPT.len()..end].copy_from_slice(self.input.text());
        for offset in 0..grid.input_rows {
            let y = PADDING + (output_rows + offset) * CELL_HEIGHT;
            let start = (grid.first_input_row + offset) * grid.columns;
            let stop = (start + grid.columns).min(end);
            if let Some(visible) = input.get(start..stop) {
                let prompt = PROMPT.len().saturating_sub(start).min(visible.len());
                canvas.text(PADDING, y, PROMPT_COLOR, &visible[..prompt]);
                canvas.text(PADDING + prompt * CELL_WIDTH, y, TEXT, &visible[prompt..]);
            }
            if self.focused && (start..start + grid.columns).contains(&grid.caret) {
                let x = PADDING + (grid.caret - start) * CELL_WIDTH;
                widgets::caret(canvas, x, y + GLYPH_HEIGHT, PROMPT_COLOR);
            }
        }
    }
}
