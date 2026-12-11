//! The Desktop's command window: read-only VFS commands, and programs of
//! the RAM catalog and installed packages that it runs as its own children
//! and whose console output it shows (docs/adr/kernel-session-parents.md).

use alloc::vec::Vec;
use core::fmt::{self, Write};
use nova_abi::user::{
    TASK_BUSY, TASK_CANCELLED, TASK_DENIED, TASK_EXITED, TASK_FAILED, TASK_FAULTED,
    TASK_FILE_MISSING, TASK_INVALID_FILE_NAME, TASK_NOT_FOUND,
};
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
    display,
    vfs::{Error, Handle, MAX_NAME, READ, TRAVERSE},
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
/// Bytes of a running program's output that one idle step moves.
const OUTPUT_STEP: usize = 512;
/// The Escape byte, which stops a running program.
const ESCAPE: u8 = nova_abi::display::ESCAPE;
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
        running: None,
        to_program: Vec::new(),
    })
}

struct Terminal<'a> {
    transcript: Transcript<'a>,
    input: Input,
    cwd: AbsolutePath,
    extent: Extent,
    back: usize,
    focused: bool,
    /// The program the Terminal runs, until it collects it.
    running: Option<u64>,
    /// Typed lines its standard input has had no room for yet.
    to_program: Vec<u8>,
}

impl Write for Terminal<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.transcript.write(text.as_bytes());
        Ok(())
    }
}

impl Terminal<'_> {
    fn submit(&mut self) {
        if self.running.is_some() {
            self.send_line();
            return;
        }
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
            ("help", "") => self.transcript.write(
                b"help  clear  echo TEXT\npwd  cd PATH  ls [PATH]  cat PATH\n\
                  run NAME [ARGS], or NAME [ARGS]: run a program; Esc stops it\n",
            ),
            ("run", "") => self.transcript.write(b"Program name required.\n"),
            ("run", line) => {
                let (name, arguments) = line.split_once(' ').unwrap_or((line, ""));
                self.start(name, arguments.trim_start());
            }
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
            (name, arguments) => self.start(name, arguments),
        }
        Ok(())
    }

    /// Run program `name`: a RAM catalog executable, with or without its
    /// `.elf` suffix, or else an installed package.
    #[inline(never)]
    fn start(&mut self, name: &str, arguments: &str) {
        let mut file = [0; nova_abi::ramfs::MAX_NAME];
        let catalog = if name.ends_with(".elf") {
            Some(name)
        } else {
            let suffixed = name.len() + 4;
            file.get_mut(..suffixed).map(|bytes| {
                bytes[..name.len()].copy_from_slice(name.as_bytes());
                bytes[name.len()..].copy_from_slice(b".elf");
                core::str::from_utf8(bytes).expect("an ASCII name")
            })
        };
        let result = match catalog.and_then(display::find_executable) {
            Some(index) => display::spawn(index, arguments),
            None => display::spawn_installed(name, arguments),
        };
        match result {
            Ok(id) => self.running = Some(id),
            Err(TASK_NOT_FOUND | TASK_FILE_MISSING | TASK_INVALID_FILE_NAME) => {
                let _ = writeln!(self, "Unknown command or program: {name}. Type help.");
            }
            Err(TASK_DENIED) => {
                let _ = writeln!(self, "{name} cannot run in the Terminal.");
            }
            Err(TASK_BUSY) => self.transcript.write(b"No room to run another program.\n"),
            Err(status) => {
                let _ = writeln!(self, "{name} did not start: status {status}.");
            }
        }
    }

    /// The prompt before the input line: none while a program runs, whose
    /// standard input the line becomes.
    fn prompt(&self) -> &'static [u8] {
        if self.running.is_some() { b"" } else { PROMPT }
    }

    /// Echo the typed line and pass it, with a newline, to the running
    /// program's standard input.
    fn send_line(&mut self) {
        let line = self.input.text();
        self.transcript.write(line);
        self.transcript.write(b"\n");
        if self.to_program.try_reserve(line.len() + 1).is_ok() {
            self.to_program.extend_from_slice(line);
            self.to_program.push(b'\n');
        }
        self.input.clear();
        self.back = 0;
        self.feed();
    }

    /// Pass waiting typed bytes to the running program, as many as fit.
    fn feed(&mut self) {
        let Some(id) = self.running else {
            self.to_program.clear();
            return;
        };
        if self.to_program.is_empty() {
            return;
        }
        if let Ok(count) = display::write_input(id, &self.to_program) {
            self.to_program.drain(..count);
        }
    }

    /// Move the running program's output to the transcript, and collect it
    /// once it has ended. Return whether the transcript changed.
    #[inline(never)]
    fn follow(&mut self) -> bool {
        let Some(id) = self.running else {
            return false;
        };
        self.feed();
        let mut bytes = [0; OUTPUT_STEP];
        let count = display::read_output(id, &mut bytes).unwrap_or(0);
        if count != 0 {
            self.transcript.write(&bytes[..count]);
            return true;
        }
        let (outcome, detail) = match display::poll_child(id) {
            Ok(None) => return false,
            Ok(Some(done)) => done,
            Err(status) => (status, 0),
        };
        self.running = None;
        self.to_program.clear();
        match (outcome, detail) {
            (TASK_EXITED, _) => {}
            (TASK_FAILED, status) => {
                let _ = writeln!(self, "[exit status {status}]");
            }
            (TASK_FAULTED, vector) => {
                let _ = writeln!(self, "[stopped by fault {vector}]");
            }
            (TASK_CANCELLED, _) => self.transcript.write(b"[stopped]\n"),
            (status, _) => {
                let _ = writeln!(self, "[lost: status {status}]");
            }
        }
        true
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
        let mut bytes = [0; MAX_OUTPUT_BYTES];
        let mut remaining = MAX_OUTPUT_BYTES;
        let mut last = b'\n';
        while remaining > 0 {
            let block = &mut bytes[..remaining];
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
        let caret = self.prompt().len() + self.input.caret();
        let cells = (self.prompt().len() + self.input.text().len()).max(caret + 1);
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
            .place_caret(position.saturating_sub(self.prompt().len()))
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
        // Escape stops a running program; its other keys edit the line
        // that goes to its standard input.
        if let (Event::Key(ESCAPE), Some(id)) = (event, self.running) {
            let _ = display::cancel(id);
            return false;
        }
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

    fn idle(&mut self) -> bool {
        let changed = self.follow();
        if changed {
            self.back = 0;
        }
        changed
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
        let prompt = self.prompt();
        let mut input = [b' '; PROMPT.len() + LINE_BYTES];
        input[..prompt.len()].copy_from_slice(prompt);
        let end = prompt.len() + self.input.text().len();
        input[prompt.len()..end].copy_from_slice(self.input.text());
        for offset in 0..grid.input_rows {
            let y = PADDING + (output_rows + offset) * CELL_HEIGHT;
            let start = (grid.first_input_row + offset) * grid.columns;
            let stop = (start + grid.columns).min(end);
            if let Some(visible) = input.get(start..stop) {
                let prompt = prompt.len().saturating_sub(start).min(visible.len());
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
