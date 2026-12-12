//! The display grant from the task's side: map the framebuffer and read input.
//! Only a child the shell started with `run-desktop` may attach. See ADR 0085.

use core::arch::asm;
use nova_abi::{
    desktop_apps::{InstalledApps, PackageName},
    desktop_settings::Theme,
    display::InputEvent,
    framebuffer::Layout,
    paint::{Band, Canvas},
    storage::vfs_packages::MAX_LIST_BYTES,
    user::{self, TASK_CONTROL_VECTOR, TASK_DISPLAY_ATTACH, TASK_INPUT_READ, TASK_OK},
};

/// The framebuffer, mapped into this task.
pub struct Display {
    base: *mut u8,
    layout: Layout,
    /// Framebuffer pixels written since attach.
    written: u64,
}

impl Display {
    pub fn dimensions(&self) -> (usize, usize) {
        (self.layout.width(), self.layout.height())
    }

    /// Framebuffer pixels written since attach, counting every write.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Copy a finished band to the framebuffer, clipped to the screen.
    pub fn show(&mut self, band: &Band<'_>) {
        let area = band.area();
        let (width, height) = self.dimensions();
        let right = area.x.saturating_add(area.width).min(width);
        let bottom = area.y.saturating_add(area.height).min(height);
        if area.x >= right {
            return;
        }
        for row in area.y..bottom {
            let source = &band.row(row - area.y)[..right - area.x];
            let start = self.row_start(area.x, row);
            for (column, &rgb) in source.iter().enumerate() {
                // SAFETY: As in `fill_rect`: the row is clipped to the
                // pixel grid of the mapping the kernel gave this task.
                unsafe {
                    start
                        .wrapping_add(column)
                        .write_volatile(self.layout.encode(rgb));
                }
            }
            self.written += source.len() as u64;
        }
    }

    fn row_start(&self, x: usize, row: usize) -> *mut u32 {
        let offset = self.layout.pixel_offset(x, row).expect("clipped pixel");
        self.base.wrapping_add(offset).cast::<u32>()
    }
}

/// Map the framebuffer. Return the kernel's status on refusal: denied without
/// the grant, busy when another task holds it, and platform unavailable
/// without a framebuffer and keyboard.
pub fn attach() -> Result<Display, u64> {
    let status: u64;
    let address: u64;
    let description: u64;
    // SAFETY: The task-control gate takes the operation in RAX and returns the
    // status in RAX, the address in RDX and the layout in RSI. It preserves
    // the other registers.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_DISPLAY_ATTACH => status,
            lateout("rdx") address,
            lateout("rsi") description,
            options(nostack, preserves_flags),
        );
    }
    if status != TASK_OK {
        return Err(status);
    }
    let layout = Layout::from_description(description).ok_or(status)?;
    Ok(Display {
        base: core::ptr::with_exposed_provenance_mut(address as usize),
        layout,
        written: 0,
    })
}

/// Return the next keyboard or pointer event, if one is pending.
pub fn read_input() -> Option<InputEvent> {
    let status: u64;
    let word: u64;
    // SAFETY: As for `attach`, with the event returned in RDX.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_INPUT_READ => status,
            lateout("rdx") word,
            options(nostack, preserves_flags),
        );
    }
    (status == TASK_OK)
        .then(|| InputEvent::decode(word))
        .flatten()
}

impl Canvas for Display {
    fn fill_rect(&mut self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        let (screen_width, screen_height) = self.dimensions();
        let right = x.saturating_add(width).min(screen_width);
        let bottom = y.saturating_add(height).min(screen_height);
        if x >= right {
            return;
        }
        let pixel = self.layout.encode(rgb);
        for row in y..bottom {
            let start = self.row_start(x, row);
            for column in 0..right - x {
                // SAFETY: The kernel mapped the whole layout read-write for
                // this task, and the rectangle is clipped to its pixel grid.
                unsafe { start.wrapping_add(column).write_volatile(pixel) };
            }
            self.written += (right - x) as u64;
        }
    }
}

/// Issue a task-control call with up to three arguments and return the
/// status with the two result registers.
fn control(operation: u64, first: u64, second: u64, third: u64) -> (u64, u64, u64) {
    let status: u64;
    let value: u64;
    let detail: u64;
    // SAFETY: The task-control gate takes the operation in RAX and arguments
    // in RDI, RSI and RDX, returns in RAX, RDX and RSI and preserves the
    // other registers. The arguments are plain values or addresses that the
    // kernel validates.
    unsafe {
        asm!(
            "int {vector}",
            vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            in("rdi") first,
            inlateout("rsi") second => detail,
            inlateout("rdx") third => value,
            options(nostack, preserves_flags),
        );
    }
    (status, value, detail)
}

fn reply((status, value, _): (u64, u64, u64)) -> Result<u64, u64> {
    if status == TASK_OK {
        Ok(value)
    } else {
        Err(status)
    }
}

/// Create a zero-filled shared buffer of `pages` and return its address.
/// Only a parent that may share buffers succeeds.
pub fn create_buffer(pages: u64) -> Result<u64, u64> {
    reply(control(user::TASK_BUFFER_CREATE, pages, 0, 0))
}

/// Grant the buffer at `address` read-write to the live child `id`.
pub fn grant_buffer(id: u64, address: u64) -> Result<u64, u64> {
    reply(control(
        user::TASK_BUFFER_GRANT,
        id,
        address,
        nova_abi::buffers::READ | nova_abi::buffers::WRITE,
    ))
}

/// Cancel and collect one of the desktop server's client tasks.
pub fn close_client(id: u64) -> Result<u64, u64> {
    reply(control(user::TASK_DESKTOP_CLOSE_CLIENT, id, 0, 0))
}

/// Destroy an owned shared buffer after its client has retired.
pub fn destroy_buffer(address: u64) -> Result<u64, u64> {
    reply(control(user::TASK_BUFFER_DESTROY, address, 0, 0))
}

/// Return this task's grant number `index`: its address and its detail.
pub fn query_grant(index: u64) -> Result<(u64, u64), u64> {
    let (status, address, detail) = control(user::TASK_BUFFER_QUERY, index, 0, 0);
    if status == TASK_OK {
        Ok((address, detail))
    } else {
        Err(status)
    }
}

/// Start a client from the desktop's own image with these argument bytes and
/// return its task identifier.
pub fn spawn_client(arguments: &str) -> Result<u64, u64> {
    spawn(0, arguments)
}

/// Start a built-in Terminal with its read-only VFS access.
pub fn spawn_terminal() -> Result<u64, u64> {
    reply(control(user::TASK_DESKTOP_SPAWN_TERMINAL, 0, 0, 0))
}

/// Start the Files client with scoped VFS metadata access.
pub fn spawn_files() -> Result<u64, u64> {
    reply(control(user::TASK_DESKTOP_SPAWN_FILES, 0, 0, 0))
}

#[inline(never)]
pub fn installed_apps() -> Result<InstalledApps, u64> {
    let mut listing = [0_u8; MAX_LIST_BYTES];
    let length = reply(control(
        user::TASK_PACKAGE,
        user::PACKAGE_LIST,
        listing.as_mut_ptr().addr() as u64,
        listing.len() as u64,
    ))?;
    let bytes = listing
        .get(..length as usize)
        .ok_or(user::TASK_BAD_ARGUMENT)?;
    InstalledApps::decode(bytes).ok_or(user::TASK_BAD_ARGUMENT)
}

pub fn spawn_package(name: PackageName) -> Result<u64, u64> {
    let mut packet = [0; nova_abi::package::MAX_NAME];
    let name = name.text().as_bytes();
    packet[..name.len()].copy_from_slice(name);
    let result = reply(control(
        user::TASK_SPAWN_PACKAGE,
        packet.as_ptr().addr() as u64,
        name.len() as u64,
        0,
    ));
    core::hint::black_box(packet);
    result
}

#[cfg(feature = "desktop-fault-probe")]
pub fn package_scope_is_read_only() -> bool {
    let packet = *b"unregistered.npkg";
    let address = packet.as_ptr().addr() as u64;
    let size = packet.len() as u64;
    let results = [
        control(user::TASK_SPAWN_DISK, address, size, 0).0,
        control(user::TASK_PACKAGE, user::PACKAGE_INSTALL, address, size).0,
        control(user::TASK_PACKAGE, user::PACKAGE_REMOVE, address, size).0,
    ];
    core::hint::black_box(packet);
    results == [user::TASK_DENIED; 3]
}

/// Start installed package `name` with these argument bytes, as a child of
/// the Terminal, and return its task identifier.
pub fn spawn_installed(name: &str, arguments: &str) -> Result<u64, u64> {
    let mut packet = [0; nova_abi::ramfs::MAX_NAME + nova_abi::args::MAX_ARGUMENT_BYTES];
    let (name, arguments) = (name.as_bytes(), arguments.as_bytes());
    if name.is_empty() || name.len() > nova_abi::ramfs::MAX_NAME {
        return Err(user::TASK_INVALID_FILE_NAME);
    }
    if arguments.len() > nova_abi::args::MAX_ARGUMENT_BYTES {
        return Err(user::TASK_BAD_ARGUMENT);
    }
    packet[..name.len()].copy_from_slice(name);
    packet[name.len()..name.len() + arguments.len()].copy_from_slice(arguments);
    let result = reply(control(
        user::TASK_SPAWN_PACKAGE,
        packet.as_ptr().addr() as u64,
        name.len() as u64,
        arguments.len() as u64,
    ));
    core::hint::black_box(packet);
    result
}

/// Move the captured console output of child `id` into `bytes`, oldest
/// first, and return the count.
pub fn read_output(id: u64, bytes: &mut [u8]) -> Result<usize, u64> {
    let count = reply(control(
        user::TASK_READ_OUTPUT,
        id,
        bytes.len() as u64,
        bytes.as_mut_ptr().addr() as u64,
    ))?;
    Ok(count as usize)
}

/// Add `bytes` to the standard input of child `id`, and return how many fit.
pub fn write_input(id: u64, bytes: &[u8]) -> Result<usize, u64> {
    let count = reply(control(
        user::TASK_WRITE_INPUT,
        id,
        bytes.len() as u64,
        bytes.as_ptr().addr() as u64,
    ))?;
    Ok(count as usize)
}

/// End the standard input of child `id`.
pub fn close_input(id: u64) -> Result<(), u64> {
    reply(control(user::TASK_CLOSE_INPUT, id, 0, 0)).map(|_| ())
}

/// Cancel live child `id` and the programs it runs.
pub fn cancel(id: u64) -> Result<(), u64> {
    reply(control(user::TASK_CANCEL, id, 0, 0)).map(|_| ())
}

/// Collect child `id` if it has ended and its output is read: its outcome,
/// such as `TASK_EXITED`, and its exit status or fault vector.
pub fn poll_child(id: u64) -> Result<Option<(u64, u64)>, u64> {
    match control(user::TASK_WAIT_DETAIL, id, 0, 0) {
        (TASK_OK, outcome, detail) => Ok(Some((outcome, detail))),
        (user::TASK_BUSY, _, _) => Ok(None),
        (status, _, _) => Err(status),
    }
}

/// Start the desktop server as this session's leader and return its child
/// id. Only the desktop session's init may
/// (docs/adr/kernel-desktop-session-init.md).
pub fn spawn_desktop_session() -> Result<u64, u64> {
    reply(control(user::TASK_SPAWN_DESKTOP_SESSION, 0, 0, 0))
}

/// Wait until child `id` ends and collect it: its outcome, such as
/// `TASK_EXITED`, and its exit status or fault vector. Only a program's
/// first task blocks here; any other parent sees `TASK_BUSY` while the
/// child runs.
pub fn wait_child(id: u64) -> Result<(u64, u64), u64> {
    match control(user::TASK_WAIT_DETAIL, id, 0, 0) {
        (TASK_OK, outcome, detail) => Ok((outcome, detail)),
        (status, _, _) => Err(status),
    }
}

/// Check and collect an exited desktop child without blocking the compositor.
pub fn poll_client(id: u64) -> Result<Option<u64>, u64> {
    match reply(control(user::TASK_WAIT_DETAIL, id, 0, 0)) {
        Ok(outcome) => Ok(Some(outcome)),
        Err(user::TASK_BUSY) => Ok(None),
        Err(status) => Err(status),
    }
}

pub fn load_theme() -> Result<Theme, u64> {
    let code = reply(control(
        user::TASK_DESKTOP_THEME,
        user::DESKTOP_THEME_LOAD,
        0,
        0,
    ))?;
    Theme::from_code(code).ok_or(user::TASK_BAD_ARGUMENT)
}

pub fn save_theme(theme: Theme) -> Result<(), u64> {
    reply(control(
        user::TASK_DESKTOP_THEME,
        user::DESKTOP_THEME_SAVE,
        theme as u64,
        0,
    ))
    .map(|_| ())
}

/// Load the Terminal's saved command history into `bytes`, which holds
/// `terminal::HISTORY_BYTES`, and return its length.
pub fn load_history(bytes: &mut [u8]) -> Result<usize, u64> {
    reply(control(
        user::TASK_TERMINAL_HISTORY,
        bytes.as_mut_ptr() as u64,
        bytes.len() as u64,
        user::TERMINAL_HISTORY_LOAD,
    ))
    .map(|count| count as usize)
}

/// Replace the Terminal's saved command history.
pub fn save_history(bytes: &[u8]) -> Result<(), u64> {
    reply(control(
        user::TASK_TERMINAL_HISTORY,
        bytes.as_ptr() as u64,
        bytes.len() as u64,
        user::TERMINAL_HISTORY_SAVE,
    ))
    .map(|_| ())
}

/// Return the RAM filesystem catalog index of the executable `name`. Catalog
/// entries start at index 1.
pub fn find_executable(name: &str) -> Option<u64> {
    (1..nova_abi::ramfs::MAX_FILES as u64).find(|&index| {
        let bytes = name.as_bytes();
        (0..=bytes.len()).all(|offset| {
            let (status, value, _) = control(user::TASK_FILE_NAME, index, offset as u64, 0);
            status == TASK_OK && value == bytes.get(offset).map_or(0, |&byte| u64::from(byte))
        })
    })
}

/// Copy the name of RAM filesystem catalog entry `index` into `name` and
/// return its length, or `None` past the catalog's end.
pub fn executable_name(index: u64, name: &mut [u8]) -> Option<usize> {
    for (offset, slot) in name.iter_mut().enumerate() {
        let (status, value, _) = control(user::TASK_FILE_NAME, index, offset as u64, 0);
        if status != TASK_OK {
            return None;
        }
        if value == 0 {
            return Some(offset);
        }
        *slot = value as u8;
    }
    Some(name.len())
}

/// Start executable `selection` with these argument bytes and return its
/// task identifier. For the desktop server, selection 0 is its own image and
/// any other selection a catalog index.
pub fn spawn(selection: u64, arguments: &str) -> Result<u64, u64> {
    let mut line = [0_u8; nova_abi::args::MAX_ARGUMENT_BYTES];
    let bytes = arguments.as_bytes();
    let line = line.get_mut(..bytes.len()).ok_or(user::TASK_BAD_ARGUMENT)?;
    line.copy_from_slice(bytes);
    let address = line.as_ptr().addr() as u64;
    let result = reply(control(
        user::TASK_SPAWN_ARGS,
        selection,
        address,
        bytes.len() as u64,
    ));
    // Keep the bytes alive until the kernel has copied them.
    core::hint::black_box(line);
    result
}

/// Let another task run.
pub fn yield_now() {
    let _ = control(user::TASK_YIELD, 0, 0, 0);
}

/// Nanoseconds since the kernel calibrated its time source.
pub fn clock_nanoseconds() -> Option<u64> {
    reply(control(user::TASK_CLOCK, 0, 0, 0)).ok()
}

/// Seconds since the Unix epoch from the platform clock, in UTC.
pub fn unix_seconds() -> Option<u64> {
    reply(control(user::TASK_UNIX_TIME, 0, 0, 0)).ok()
}
