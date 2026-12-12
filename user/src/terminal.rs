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
    terminal::{COLUMNS, History, Input, LINE_BYTES, Transcript, common_prefix},
    vfs::AbsolutePath,
    widgets::{self, CELL_WIDTH, GLYPH_HEIGHT},
};
use nova_user::{
    display,
    vfs::{Error, Handle, MAX_NAME, READ, TRAVERSE},
    window::{self, Application, ClipboardError},
};

const BACKGROUND: u32 = 0x10_18_24;
const TEXT: u32 = 0xe6_ec_f2;
const PROMPT_COLOR: u32 = 0x64_e8_bc;
const CURSOR: u32 = PROMPT_COLOR;
const SELECTION: u32 = 0x35_61_69;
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
/// Control bytes of Ctrl with a letter.
const fn ctrl(letter: u8) -> u8 {
    letter & 0x1f
}
/// The Terminal's own commands, for Tab completion.
const BUILTINS: [&str; 9] = [
    "cat", "cd", "clear", "echo", "help", "history", "ls", "pwd", "run",
];
/// The most completions Tab gathers or lists.
const MAX_MATCHES: usize = 32;
// Each row may also paint one selection rectangle.
const _: () = assert!(MAX_ROWS * (COLUMNS.div_ceil(4) + 2) + 2 <= MAX_COMMANDS);

#[inline(never)]
pub fn run() -> u64 {
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(HISTORY_BYTES).is_err() {
        return 1;
    }
    bytes.resize(HISTORY_BYTES, 0);
    let mut transcript = Transcript::new(&mut bytes);
    transcript.write(b"Type help for commands.\n");
    // Commands entered in earlier sessions (docs/adr/gui-terminal-history.md).
    let mut history = History::default();
    let mut saved = [0; nova_abi::terminal::HISTORY_BYTES];
    if let Ok(count) = display::load_history(&mut saved) {
        history.restore(&saved[..count]);
    }
    window::run(&mut Terminal {
        transcript,
        input: Input::default(),
        cwd: AbsolutePath::default(),
        extent: RASTER_EXTENT,
        back: 0,
        focused: false,
        running: None,
        to_program: Vec::new(),
        history,
        closing: false,
        selection: None,
        selecting: false,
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
    /// Entered commands, for Up and Down.
    history: History,
    /// Ctrl+D ends the program's input once the typed bytes have gone.
    closing: bool,
    /// Selected output, from the anchor to the end, as transcript rows and
    /// columns at the current width (docs/adr/gui-clipboard.md).
    selection: Option<(Cell, Cell)>,
    /// A press in the output selects while the pointer moves.
    selecting: bool,
}

/// A transcript row and column.
type Cell = (usize, usize);

impl Write for Terminal<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.transcript.write(text.as_bytes());
        Ok(())
    }
}

impl Terminal<'_> {
    /// Keep the history for later sessions. Without a writable volume it
    /// lasts only as long as the window; the kernel logs why.
    fn save_history(&mut self) {
        let _ = display::save_history(self.history.bytes());
    }

    fn submit(&mut self) {
        if self.running.is_some() {
            self.send_line();
            return;
        }
        // Commands and their arguments are UTF-8 (docs/adr/gui-cyrillic.md).
        let mut command = [0; 2 * LINE_BYTES];
        let length = nova_abi::text::encode_all(self.input.text(), &mut command);
        let line = core::str::from_utf8(&command[..length]).expect("encoded cells");
        self.transcript.write(PROMPT);
        self.transcript.write_cells(self.input.text());
        self.transcript.write(b"\n");
        if self.history.push(self.input.text()) {
            self.save_history();
        }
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
                b"help  clear  echo TEXT  history [-c]\npwd  cd PATH  ls [PATH]  cat PATH\n\
                  run NAME [ARGS], or NAME [ARGS]: run a program\n\
                  Keys: Up/Down history, Tab completes, PgUp/PgDn scroll,\n\
                  Ctrl+C or Esc stops a program, Ctrl+D ends its input,\n\
                  Ctrl+L clears, Ctrl+A/E start/end, Ctrl+U/K/W delete\n",
            ),
            ("history", "-c") => {
                self.history.restore(&[]);
                self.save_history();
            }
            ("history", "") => {
                for (index, line) in self.history.entries().enumerate() {
                    let mut number = *b"    0  ";
                    let mut value = index + 1;
                    for slot in number[..5].iter_mut().rev() {
                        if value == 0 {
                            break;
                        }
                        *slot = b'0' + (value % 10) as u8;
                        value /= 10;
                    }
                    self.transcript.write(&number);
                    self.transcript.write_cells(line);
                    self.transcript.write(b"\n");
                }
            }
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
        self.transcript.write_cells(self.input.text());
        self.transcript.write(b"\n");
        self.queue_typed();
        if self.to_program.try_reserve(1).is_ok() {
            self.to_program.push(b'\n');
        }
        self.input.clear();
        self.back = 0;
        self.feed();
    }

    /// Queue the typed line, as UTF-8, for the running program.
    fn queue_typed(&mut self) {
        let mut bytes = [0; 2 * LINE_BYTES];
        let length = nova_abi::text::encode_all(self.input.text(), &mut bytes);
        if self.to_program.try_reserve(length).is_ok() {
            self.to_program.extend_from_slice(&bytes[..length]);
        }
    }

    /// Pass waiting typed bytes to the running program, as many as fit.
    fn feed(&mut self) {
        let Some(id) = self.running else {
            self.to_program.clear();
            self.closing = false;
            return;
        };
        if self.to_program.is_empty() && !self.closing {
            return;
        }
        if let Ok(count) = display::write_input(id, &self.to_program) {
            self.to_program.drain(..count);
        }
        if self.to_program.is_empty() && core::mem::take(&mut self.closing) {
            let _ = display::close_input(id);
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
        self.closing = false;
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

    /// Ctrl+C: stop the running program, or else drop the typed line.
    fn interrupt(&mut self) -> bool {
        self.transcript.write(self.prompt());
        self.transcript.write_cells(self.input.text());
        self.transcript.write(b"^C\n");
        self.input.clear();
        if let Some(id) = self.running {
            let _ = display::cancel(id);
        }
        true
    }

    /// Ctrl+D: pass the typed text, without a newline, to the running
    /// program and end its standard input.
    fn end_input(&mut self) -> bool {
        let Some(id) = self.running else {
            return false;
        };
        self.transcript.write_cells(self.input.text());
        self.queue_typed();
        self.input.clear();
        let _ = id;
        self.closing = true;
        self.feed();
        true
    }

    /// Tab: complete the word before the caret, a command name as the first
    /// word and a path after it. Several matches extend the word as far as
    /// they agree, and list themselves when they do not.
    #[inline(never)]
    fn complete(&mut self) -> bool {
        let (start, word) = self.input.word_at_caret();
        let mut typed = [0; LINE_BYTES];
        let typed = &mut typed[..word.len()];
        typed.copy_from_slice(word);
        let mut matches = Matches::default();
        if start == 0 && self.running.is_none() {
            matches.skip = typed.len();
            self.command_matches(typed, &mut matches);
        } else {
            self.path_matches(typed, &mut matches);
        }
        let Some(first) = matches.first() else {
            return false;
        };
        let mut shared = first.len();
        for name in matches.iter() {
            shared = shared.min(common_prefix(first, name));
        }
        let skip = matches.skip;
        if shared > skip {
            let mut extension = [0; LINE_BYTES];
            let length = shared - skip;
            extension[..length].copy_from_slice(&first[skip..shared]);
            let mut changed = self.input.insert(&extension[..length]);
            if matches.count == 1 {
                changed |= self
                    .input
                    .insert(if matches.directory { b"/" } else { b" " });
            }
            return changed;
        }
        if matches.count == 1 {
            return false;
        }
        self.transcript.write(self.prompt());
        self.transcript.write_cells(self.input.text());
        self.transcript.write(b"\n");
        for (index, name) in matches.iter().enumerate() {
            if index != 0 {
                self.transcript.write(b"  ");
            }
            self.transcript.write(name);
        }
        self.transcript.write(b"\n");
        true
    }

    /// The Terminal's commands, catalog programs and installed packages that
    /// start with `typed`.
    fn command_matches(&self, typed: &[u8], matches: &mut Matches) {
        for name in BUILTINS {
            matches.offer(typed, name.as_bytes());
        }
        let mut name = [0; nova_abi::ramfs::MAX_NAME];
        for index in 1..nova_abi::ramfs::MAX_FILES as u64 {
            let Some(length) = display::executable_name(index, &mut name) else {
                break;
            };
            let name = &name[..length];
            matches.offer(typed, name.strip_suffix(b".elf").unwrap_or(name));
        }
        if let Ok(apps) = display::installed_apps() {
            for app in apps.names() {
                matches.offer(typed, app.text().as_bytes());
            }
        }
    }

    /// The entries of the typed path's directory that start with its last
    /// part.
    fn path_matches(&self, typed: &[u8], matches: &mut Matches) {
        let (directory, part) = match typed.iter().rposition(|&byte| byte == b'/') {
            Some(slash) => (&typed[..=slash], &typed[slash + 1..]),
            None => (&b""[..], typed),
        };
        let Ok(directory) = core::str::from_utf8(directory) else {
            return;
        };
        let Ok(path) = self.resolve(if directory.is_empty() { "." } else { directory }) else {
            return;
        };
        let Ok(mut listing) = Handle::open(path.text(), TRAVERSE) else {
            return;
        };
        let mut name = [0; MAX_NAME];
        for _ in 0..64 {
            let Ok(Some(entry)) = listing.next(&mut name) else {
                break;
            };
            matches.offer(part, entry.as_bytes());
        }
        matches.skip = part.len();
        if matches.count == 1
            && let Some(only) = matches.first()
            && let Ok(only) = core::str::from_utf8(only)
            && let Ok(full) = path.resolve(only).ok_or(Error::InvalidPath)
        {
            matches.directory = Handle::open(full.text(), TRAVERSE).is_ok();
        }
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

    /// Scroll the output a page back (older) or forward.
    fn scroll(&mut self, older: bool) -> bool {
        let page = self.grid().output_rows.saturating_sub(1).max(1) as isize;
        self.scroll_rows(if older { page } else { -page })
    }

    /// Scroll the output `rows` back into older lines, or forward when
    /// negative.
    fn scroll_rows(&mut self, rows: isize) -> bool {
        let grid = self.grid();
        let maximum = self
            .transcript
            .rows(grid.columns)
            .count()
            .saturating_sub(grid.output_rows);
        let next = self.back.saturating_add_signed(rows).min(maximum);
        core::mem::replace(&mut self.back, next) != next
    }

    fn visible_output(&self, grid: &Grid) -> (usize, usize) {
        let total = self.transcript.rows(grid.columns).count();
        let first = total.saturating_sub(grid.output_rows + self.back);
        (first, (total - first).min(grid.output_rows))
    }

    /// The transcript cell under a pointer position in the output, clamped
    /// to the visible rows.
    fn output_cell(&self, x: usize, y: usize) -> Option<Cell> {
        let grid = self.grid();
        let (first, rows) = self.visible_output(&grid);
        if rows == 0 {
            return None;
        }
        let row = (y.saturating_sub(PADDING) / CELL_HEIGHT).min(rows - 1);
        let column = widgets::text_column(x, PADDING).min(grid.columns);
        Some((first + row, column))
    }

    /// The selection's first and last cells in transcript order.
    fn ordered_selection(&self) -> Option<(Cell, Cell)> {
        let (anchor, end) = self.selection?;
        (anchor != end).then(|| (anchor.min(end), anchor.max(end)))
    }

    /// Selected columns of transcript row `row` holding `length` cells; a
    /// selected line end counts as one more column.
    fn selected_columns(&self, row: usize, length: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered_selection()?;
        if row < start.0 || row > end.0 {
            return None;
        }
        let from = if row == start.0 { start.1 } else { 0 };
        let to = if row == end.0 { end.1 } else { length + 1 };
        let to = to.min(length + 1).min(self.grid().columns);
        (from < to).then_some((from, to))
    }

    /// Put the selected output on the clipboard as UTF-8, and drop the
    /// selection.
    #[inline(never)]
    fn copy_selection(&mut self) -> bool {
        let Some((start, end)) = self.ordered_selection() else {
            return false;
        };
        let columns = self.grid().columns;
        let mut cells = Vec::new();
        for (index, row) in self
            .transcript
            .rows(columns)
            .enumerate()
            .skip(start.0)
            .take(end.0 - start.0 + 1)
        {
            let text = row.text();
            let from = if index == start.0 { start.1 } else { 0 }.min(text.len());
            let to = if index == end.0 { end.1 } else { text.len() }.min(text.len());
            let line_end = index != end.0 || end.1 > text.len();
            let piece = &text[from..to.max(from)];
            if cells.try_reserve(piece.len() + 1).is_err() {
                break;
            }
            cells.extend_from_slice(piece);
            if line_end && !row.continues() {
                cells.push(b'\n');
            }
        }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(cells.len() * 2).is_ok() {
            bytes.resize(cells.len() * 2, 0);
            let length = nova_abi::text::encode_all(&cells, &mut bytes);
            if let Err(error) = window::copy(&bytes[..length]) {
                self.transcript.write(clipboard_message(error));
            }
        }
        self.selection = None;
        true
    }

    /// Type the clipboard's text. At the prompt only its first line goes
    /// in, so a paste never runs a command by itself; a running program
    /// gets every line.
    #[inline(never)]
    fn paste(&mut self) -> bool {
        let mut bytes = Vec::new();
        let result = window::paste(|chunk| {
            let room = bytes.try_reserve(chunk.len()).is_ok();
            if room {
                bytes.extend_from_slice(chunk);
            }
            room
        });
        if let Err(error) = result {
            self.transcript.write(clipboard_message(error));
            return true;
        }
        let mut stop = false;
        nova_abi::text::decode_all(&bytes, |cell| match cell {
            _ if stop => {}
            b'\r' => {}
            b'\n' if self.running.is_some() => self.send_line(),
            b'\n' => stop = true,
            b'\t' => {
                self.input.key(b' ');
            }
            cell => {
                self.input.key(cell);
            }
        });
        true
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

/// The names Tab completion found, in one heap buffer.
#[derive(Default)]
struct Matches {
    names: Vec<u8>,
    ends: [usize; MAX_MATCHES],
    count: usize,
    /// How much of each name the user typed already.
    skip: usize,
    /// Whether the only match is a directory.
    directory: bool,
}

impl Matches {
    fn offer(&mut self, typed: &[u8], name: &[u8]) {
        if !name.starts_with(typed)
            || self.count == MAX_MATCHES
            || self.iter().any(|known| known == name)
            || self.names.try_reserve(name.len()).is_err()
        {
            return;
        }
        self.names.extend_from_slice(name);
        self.ends[self.count] = self.names.len();
        self.count += 1;
    }

    fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.count).map(|index| {
            let start = index
                .checked_sub(1)
                .map_or(0, |previous| self.ends[previous]);
            &self.names[start..self.ends[index]]
        })
    }

    fn first(&self) -> Option<&[u8]> {
        self.iter().next()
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
        if let Event::Key(byte) = event
            && byte != ctrl(b'c')
            && byte != ctrl(b'v')
        {
            self.selection = None;
        }
        let changed = match event {
            Event::Key(b'\r' | b'\n') => {
                self.submit();
                true
            }
            Event::Key(byte) if byte == ctrl(b'c') && self.ordered_selection().is_some() => {
                self.copy_selection()
            }
            Event::Navigation(NavigationKey::Copy) => return self.copy_selection(),
            Event::Key(byte) if byte == ctrl(b'v') => self.paste(),
            Event::Navigation(NavigationKey::Paste) => self.paste(),
            Event::Key(byte) if byte == ctrl(b'c') => self.interrupt(),
            Event::Key(byte) if byte == ctrl(b'd') => self.end_input(),
            Event::Key(byte) if byte == ctrl(b'l') => {
                self.transcript.clear();
                true
            }
            Event::Key(byte) if byte == ctrl(b'a') => self.input.navigate(NavigationKey::Home),
            Event::Key(byte) if byte == ctrl(b'e') => self.input.navigate(NavigationKey::End),
            Event::Key(byte) if byte == ctrl(b'u') => self.input.delete_to_start(),
            Event::Key(byte) if byte == ctrl(b'k') => self.input.delete_to_end(),
            Event::Key(byte) if byte == ctrl(b'w') => self.input.delete_word(),
            Event::Key(b'\t') => self.complete(),
            Event::Key(byte) => self.input.key(byte),
            Event::Navigation(NavigationKey::Up) => self.history.older(&mut self.input),
            Event::Navigation(NavigationKey::Down) => self.history.newer(&mut self.input),
            Event::Navigation(NavigationKey::PageUp) => return self.scroll(true),
            Event::Navigation(NavigationKey::PageDown) => return self.scroll(false),
            // A notch toward the user scrolls toward newer output.
            Event::Wheel { delta, .. } => return self.scroll_rows(-3 * isize::from(delta)),
            Event::Navigation(key) => self.input.navigate(key),
            Event::Press { x, y } => {
                let (x, y) = (x.into(), y.into());
                let cleared = self.selection.take().is_some();
                let grid = self.grid();
                let (_, output_rows) = self.visible_output(&grid);
                if y >= PADDING + output_rows * CELL_HEIGHT {
                    return self.click_input(x, y) | cleared;
                }
                self.selection = self.output_cell(x, y).map(|cell| (cell, cell));
                self.selecting = self.selection.is_some();
                return cleared;
            }
            Event::Move { x, y } if self.selecting => {
                let Some(cell) = self.output_cell(x.into(), y.into()) else {
                    return false;
                };
                let Some((_, end)) = self.selection.as_mut() else {
                    return false;
                };
                return core::mem::replace(end, cell) != cell;
            }
            Event::Release { .. } => {
                self.selecting = false;
                return false;
            }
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
        self.selection = None;
    }

    fn idle(&mut self) -> bool {
        let changed = self.follow();
        if changed {
            self.back = 0;
            self.selection = None;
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
            if let Some((from, to)) = self.selected_columns(first + row, line.text().len()) {
                canvas.fill_rect(
                    PADDING + from * CELL_WIDTH,
                    PADDING + row * CELL_HEIGHT - 1,
                    (to - from) * CELL_WIDTH,
                    CELL_HEIGHT,
                    SELECTION,
                );
            }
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
            if (start..start + grid.columns).contains(&grid.caret) {
                // A block cursor, solid with its character inverted while
                // the window has focus, and hollow without it.
                let x = PADDING + (grid.caret - start) * CELL_WIDTH;
                let top = y.saturating_sub(1);
                let (width, height) = (CELL_WIDTH, GLYPH_HEIGHT + 2);
                if self.focused {
                    canvas.fill_rect(x, top, width, height, CURSOR);
                    if grid.caret < end {
                        canvas.text(x, y, BACKGROUND, &input[grid.caret..=grid.caret]);
                    }
                } else {
                    canvas.fill_rect(x, top, width, 1, CURSOR);
                    canvas.fill_rect(x, top + height - 1, width, 1, CURSOR);
                    canvas.fill_rect(x, top, 1, height, CURSOR);
                    canvas.fill_rect(x + width - 1, top, 1, height, CURSOR);
                }
            }
        }
    }
}

fn clipboard_message(error: ClipboardError) -> &'static [u8] {
    match error {
        ClipboardError::Denied => b"[the clipboard is unavailable]\n",
        ClipboardError::TooLarge => b"[too much text for the clipboard]\n",
        ClipboardError::Failed => b"[the clipboard did not answer]\n",
    }
}
