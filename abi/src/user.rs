use crate::FRAME_SIZE;

pub const TEXT_BASE: u64 = 0x40_0000;
pub const DATA_BASE: u64 = TEXT_BASE + FRAME_SIZE;
pub const SMALL_PAGE_TABLE_SPAN: u64 = 512 * FRAME_SIZE;
/// The stack region (docs/adr/kernel-user-stack.md). It lies in the leaf
/// table that maps `TEXT_BASE`, which every image uses, so a stack adds no
/// table. A task's stack holds the pages just below `STACK_TOP`; the pages
/// below them down to `STACK_GUARD` stay unmapped and catch an overflow.
pub const STACK_GUARD: u64 = 0x41_f000;
/// The lowest page a stack may use.
pub const STACK_LIMIT: u64 = STACK_GUARD + FRAME_SIZE;
/// The initial stack pointer, 0x5e0000 before the shared window grew to 64
/// pages (docs/adr/kernel-task-pool.md).
pub const STACK_TOP: u64 = 0x5b_0000;
/// The stack's top page, which holds the initial argument stack.
pub const STACK_BASE: u64 = STACK_TOP - FRAME_SIZE;
/// The most pages a stack may have.
pub const MAX_STACK_PAGES: usize = ((STACK_TOP - STACK_LIMIT) / FRAME_SIZE) as usize;
/// The end of the virtual range no image may load into: the stack region
/// and the shared-buffer window above it.
pub const RESERVED_END: u64 = STACK_TOP + crate::buffers::WINDOW_PAGES as u64 * FRAME_SIZE;
const _: () = assert!(
    STACK_GUARD & !(SMALL_PAGE_TABLE_SPAN - 1) == TEXT_BASE
        && RESERVED_END <= TEXT_BASE + SMALL_PAGE_TABLE_SPAN
        // General images load their text at 0x5ff000 (`link-general.ld`).
        && RESERVED_END <= 0x5f_f000
        && STACK_GUARD >= EXTENDED_DATA_BASE + FRAME_SIZE
);

/// The stack of `pages` pages: its lowest address.
pub const fn stack_bottom(pages: usize) -> u64 {
    STACK_TOP - pages as u64 * FRAME_SIZE
}
/// The start of every task's heap region, the third GiB of the address
/// space. Its directory and leaf tables are allocated as the heap grows,
/// and only the domain's frame quota bounds the growth (ADR 0106).
pub const HEAP_BASE: u64 = 0x8000_0000;
/// The pages of the heap region: one GiB, one directory table.
pub const HEAP_REGION_PAGES: usize = 512 * 512;
pub const EXTENDED_TEXT_BASE: u64 = 0x41_0000;
pub const EXTENDED_DATA_BASE: u64 = 0x41_4000;

pub const EXIT_VECTOR: u64 = 0x80;
pub const IPC_VECTOR: u64 = 0x81;
pub const RUN_SERVICE_VECTOR: u64 = 0x82;
pub const CONSOLE_WRITE_VECTOR: u64 = 0x83;
pub const TASK_CONTROL_VECTOR: u64 = 0x84;
pub const INCREMENT_MODE: u64 = 1;
pub const LAUNCHER_MODE: u64 = 2;
pub const INIT_MODE: u64 = 3;
pub const HEALTH_SERVICE_MODE: u64 = 4;
pub const WORKER_SERVICE_MODE: u64 = 5;
/// Startup mode of the shared-buffer supervisor and of its workers.
pub const BUFFERS_MODE: u64 = 6;
pub const BUFFER_WORKER_MODE: u64 = 7;
/// The supervisor writes this word at the start of its buffer. A worker
/// checks it and writes it plus one in the following word.
pub const BUFFER_MARKER: u64 = 0x4e4f_5641_4255_4630;
pub const TASK_SPAWN: u64 = 0;
pub const TASK_WAIT: u64 = 1;
pub const TASK_YIELD: u64 = 2;
pub const TASK_GRANT_IPC: u64 = 3;
pub const TASK_READ_CONSOLE: u64 = 4;
pub const TASK_FILE_NAME: u64 = 5;
pub const TASK_STORAGE: u64 = 6;
pub const TASK_WAIT_DETAIL: u64 = 7;
pub const TASK_HEAP_GROW: u64 = 8;
pub const TASK_HEAP_SHRINK: u64 = 9;
pub const TASK_SPAWN_ARGS: u64 = 10;
pub const TASK_READ_FILE: u64 = 11;
pub const TASK_SPAWN_FILE_WRITER: u64 = 12;
pub const TASK_WRITE_FILE: u64 = 13;
pub const TASK_LIST_FILES: u64 = 14;
pub const TASK_REMOVE_FILE: u64 = 15;
pub const TASK_RENAME_FILE: u64 = 16;
pub const TASK_READ_FILE_AT: u64 = 17;
pub const TASK_WRITE_FILE_AT: u64 = 18;
pub const TASK_SPAWN_DISK: u64 = 19;
pub const TASK_SPAWN_PACKAGE: u64 = 20;
pub const TASK_PACKAGE: u64 = 21;
pub const TASK_SPAWN_UDP: u64 = 22;
pub const TASK_UDP_EXCHANGE: u64 = 23;
pub const TASK_SPAWN_TCP: u64 = 24;
pub const TASK_TCP_EXCHANGE: u64 = 25;
pub const TASK_TCP_OPEN: u64 = 26;
pub const TASK_TCP_WRITE: u64 = 27;
pub const TASK_TCP_READ: u64 = 28;
pub const TASK_TCP_FINISH: u64 = 29;
pub const TASK_TCP_CLOSE: u64 = 30;
pub const TASK_SECURE_RANDOM: u64 = 31;
pub const TASK_UNIX_TIME: u64 = 32;
pub const TASK_SPAWN_REPOSITORY: u64 = 33;
pub const TASK_STAGE_PACKAGE: u64 = 34;
pub const TASK_VFS_OPEN: u64 = 35;
pub const TASK_VFS_READ: u64 = 36;
pub const TASK_VFS_NEXT: u64 = 37;
pub const TASK_VFS_CLOSE: u64 = 38;
pub const TASK_VFS_CREATE: u64 = 39;
pub const TASK_VFS_WRITE: u64 = 40;
pub const TASK_VFS_SEEK: u64 = 41;
pub const TASK_VFS_RENAME: u64 = 42;
pub const TASK_VFS_REMOVE: u64 = 43;
/// Map a new zeroed shared buffer of RDI pages into the supervisor and
/// return its address.
pub const TASK_BUFFER_CREATE: u64 = 44;
/// Map the buffer at RSI into child RDI with the rights in RDX and return
/// its address in the child.
pub const TASK_BUFFER_GRANT: u64 = 45;
/// Unmap the buffer at RSI from child RDI.
pub const TASK_BUFFER_REVOKE: u64 = 46;
/// Revoke every grant of the buffer at RDI, unmap it and free its frames.
pub const TASK_BUFFER_DESTROY: u64 = 47;
/// Return the address of the caller's grant number RDI, with its rights and
/// size in the auxiliary value.
pub const TASK_BUFFER_QUERY: u64 = 48;
/// Spawn a shell child like TASK_SPAWN_ARGS, with the right to attach the display.
pub const TASK_SPAWN_DISPLAY: u64 = 49;
/// Map the framebuffer into a display-granted child at DISPLAY_BASE. Return the
/// first pixel's address, with the packed layout in the auxiliary value.
pub const TASK_DISPLAY_ATTACH: u64 = 50;
/// Return the next keyboard or pointer event of the attached child, encoded by
/// `display::InputEvent`, or TASK_NOT_FOUND when none is pending.
pub const TASK_INPUT_READ: u64 = 51;
/// Write console text from the caller's stack in one call, so no other
/// console output can split it. Every byte must pass `console_byte`.
pub const TASK_CONSOLE_WRITE: u64 = 52;
/// The most bytes one TASK_CONSOLE_WRITE accepts.
pub const CONSOLE_WRITE_MAX: usize = 256;
/// Create a child of the domain in the caller's capability slot RDI. Return
/// the slot of the new domain's capability, with its domain index in the
/// auxiliary value. See ADR 0094.
pub const TASK_DOMAIN_CREATE: u64 = 53;
/// Destroy the domain in capability slot RDI and everything below it, and
/// cancel their tasks. Return the tasks cancelled, with the domains removed
/// in the auxiliary value.
pub const TASK_DOMAIN_DESTROY: u64 = 54;
/// Spawn a child from the caller's own image in the domain in capability
/// slot RDI, with the argument text at RSI of RDX bytes. Return its task ID.
pub const TASK_DOMAIN_SPAWN: u64 = 55;
/// Return the live tasks in the domain in capability slot RDI and below it,
/// with the capability's rights in bits 7–0 of the auxiliary value and the
/// domains in that subtree in bits 63–8 (ADR 0099).
pub const TASK_DOMAIN_QUERY: u64 = 56;
/// Return the units of one resource charged to the domain in capability
/// slot RDI and below it, with the units charged to that domain itself in
/// the auxiliary value. RDI holds the slot in bits 7–0 and the resource,
/// from `domains::Resource`, in bits 15–8; resource 0 is frames. See ADR
/// 0095 and ADR 0097.
pub const TASK_DOMAIN_MEMORY: u64 = 57;
/// Set the guarantee (RSI) and limit (RDX) of one resource of the domain in
/// capability slot RDI, encoded as for TASK_DOMAIN_MEMORY. See ADR 0096 and
/// ADR 0097.
pub const TASK_DOMAIN_CONFIGURE: u64 = 58;
/// Return the guarantee of one resource of the domain in capability slot
/// RDI, encoded as for TASK_DOMAIN_MEMORY, with its limit in the auxiliary
/// value. See ADR 0096 and ADR 0097.
pub const TASK_DOMAIN_QUOTAS: u64 = 59;
/// Empty the caller's capability slot RDI without destroying its domain.
/// See ADR 0099.
pub const TASK_DOMAIN_RELEASE: u64 = 60;
/// Create a mailbox charged to the domain in capability slot RDI, which
/// needs the create right. Return its handle; the caller may send, receive,
/// grant and destroy. See ADR 0104.
pub const TASK_MAILBOX_CREATE: u64 = 61;
/// Grant the live child with ID RSI the rights RDX of the mailbox with
/// handle RDI: send (1), receive (2) or both (3). Only the creator grants.
pub const TASK_MAILBOX_GRANT: u64 = 62;
/// Send the value RSI to the mailbox with handle RDI. A full mailbox
/// returns TASK_BUSY.
pub const TASK_MAILBOX_SEND: u64 = 63;
/// Take the pending value of the mailbox with handle RDI. An empty mailbox
/// returns TASK_EMPTY.
pub const TASK_MAILBOX_RECEIVE: u64 = 64;
/// Destroy the mailbox with handle RDI and revoke its grants. Only the
/// creator destroys.
pub const TASK_MAILBOX_DESTROY: u64 = 65;
/// Cancel and collect the desktop server's child with identity RDI.
/// Also collects a child that has already exited or faulted.
pub const TASK_DESKTOP_CLOSE_CLIENT: u64 = 66;
/// Take the pending value of the mailbox with handle RDI like
/// TASK_MAILBOX_RECEIVE, but wait while it is empty until a send fills it.
/// One task waits on a mailbox at a time; another returns TASK_BUSY. A
/// destroyed mailbox ends the wait with TASK_NOT_FOUND, and a wait that no
/// task could answer, because every live task waits, ends with TASK_EMPTY.
/// See ADR 0114.
pub const TASK_MAILBOX_WAIT: u64 = 67;
/// FIFO blocking receive. An exclusive waiter still returns busy to peers.
pub const TASK_MAILBOX_WAIT_QUEUE: u64 = 94;
/// Start the desktop image in Terminal mode with read-only VFS access.
/// Only the Desktop parent may issue this operation. The Terminal may run
/// programs of the RAM catalog and installed packages as its own children,
/// one at a time (docs/adr/kernel-session-parents.md).
pub const TASK_DESKTOP_SPAWN_TERMINAL: u64 = 68;
/// Return the CPU time, in nanoseconds, of the domain in capability slot RDI
/// and every domain below it, with the domain's own time in the auxiliary
/// value. The time covers retired tasks and live tasks up to their last
/// release of a CPU, kernel work on their behalf included. See ADR 0121.
pub const TASK_DOMAIN_TIME: u64 = 69;
/// Set the CPU guarantee (RSI) and limit (RDX) of the domain in capability
/// slot RDI, in microseconds of CPU time per period of
/// `time::CPU_PERIOD_US` across the machine. The rules of
/// TASK_DOMAIN_CONFIGURE apply. See ADR 0122.
pub const TASK_DOMAIN_CPU: u64 = 70;
/// Return the CPU guarantee of the domain in capability slot RDI, with its
/// limit in the auxiliary value, in microseconds per period. See ADR 0122.
pub const TASK_DOMAIN_CPU_QUOTAS: u64 = 71;
/// Return the nanoseconds since the kernel calibrated its time source, or
/// TASK_PLATFORM_UNAVAILABLE without one. See ADR 0122.
pub const TASK_CLOCK: u64 = 72;
pub const DESKTOP_TERMINAL_MODE: &str = "terminal";
/// Start the desktop image in Files mode with scoped VFS metadata access.
pub const TASK_DESKTOP_SPAWN_FILES: u64 = 73;
pub const DESKTOP_FILES_MODE: &str = "files";
/// Load (RDI = 0) or save (RDI = 1, theme in RSI) the display owner's theme.
pub const TASK_DESKTOP_THEME: u64 = 74;
pub const DESKTOP_THEME_LOAD: u64 = 0;
pub const DESKTOP_THEME_SAVE: u64 = 1;
/// Set the CPU weight (RSI) of the domain in capability slot RDI, from 1 to
/// `domains::MAX_CPU_WEIGHT`, or with RSI zero only read it, and return the
/// weight in effect. Setting follows the rules of TASK_DOMAIN_CPU; reading
/// needs the read right. See ADR 0124.
pub const TASK_DOMAIN_CPU_WEIGHT: u64 = 75;
/// Dedicate RSI whole cores, every hardware thread of each, to the child of
/// the root in capability slot RDI, or with RSI zero release its set, and
/// return the logical CPUs of the set in effect. The domain's CPU guarantee
/// must cover one period per logical CPU. Setting follows the rules of
/// TASK_DOMAIN_CPU. See ADR 0125.
pub const TASK_DOMAIN_CPU_SET: u64 = 76;
/// Bind the domain in capability slot RDI bits 7–0 to a directory of the
/// data volume, which becomes `/data` for the domain's tasks and those
/// below it. The path, of RDI bits 15–8 bytes at RSI, is a `/data/...`
/// path in the namespace the domain has in effect: the whole volume, or
/// the one it inherits. Missing directories are created, owned by RDX; the
/// last must be owned by RDX. Return the directory's identity. Needs the
/// configure right, a version-2 volume and an owner that no other tenant's
/// namespace uses. See ADR 0128.
pub const TASK_DOMAIN_NAMESPACE: u64 = 77;
/// Set the disk quota of the tenant in capability slot RDI bits 7–0, which
/// must hold its own namespace with no namespace above it. RDI bits 15–8
/// select the resource: `DISK_BLOCKS` takes a guarantee (RSI) and a limit
/// (RDX) in 4 KiB data blocks, and `DISK_RECORDS` a limit (RDX) of records,
/// with RSI zero. A limit of zero is none. Needs the configure right. See
/// ADR 0129.
pub const TASK_DOMAIN_DISK: u64 = 78;
/// Return what the namespace owner of the domain in capability slot RDI
/// bits 7–0 uses of the resource in RDI bits 15–8, with its limit in the
/// auxiliary value. Needs the read right. See ADR 0129.
pub const TASK_DOMAIN_DISK_USAGE: u64 = 79;
/// Set the disk I/O guarantee (RSI) and limit (RDX, zero for none) per
/// period of the domain in capability slot RDI bits 7–0, in the unit of RDI
/// bits 15–8: `IO_REQUESTS` or `IO_SECTORS`. Needs the configure right and
/// a caller outside the domain. On the root, RSI is the device's capacity
/// per period, of which guarantees are carved, and RDX must be zero. See
/// ADR 0130.
pub const TASK_DOMAIN_IO: u64 = 80;
/// Return the requests or sectors, by RDI bits 15–8, that the subtree of the
/// domain in capability slot RDI bits 7–0 used in all, with its busiest
/// period in the auxiliary value. Needs the read right. See ADR 0130.
pub const TASK_DOMAIN_IO_USAGE: u64 = 81;
/// Copy up to RSI bytes of the captured console output of the caller's
/// child with identity RDI to the caller's memory at RDX, oldest first, and
/// return the count. A child of a task that is itself a child, such as a
/// program the desktop Terminal runs, writes its console output to a buffer
/// of `CHILD_OUTPUT_BYTES` instead of the console, and waits while it is
/// full. The output stays readable after the child ends, until the parent
/// collects it. See docs/adr/kernel-session-parents.md.
pub const TASK_READ_OUTPUT: u64 = 82;
/// Cancel the caller's live child with identity RDI, and its own children
/// with it. The child stays to be collected by a wait, which returns
/// TASK_CANCELLED. See docs/adr/kernel-session-parents.md.
pub const TASK_CANCEL: u64 = 83;
/// Captured console output a child may hold before its writes wait.
pub const CHILD_OUTPUT_BYTES: usize = 4096;
/// Copy up to RSI bytes from the caller's memory at RDX to the standard
/// input of the caller's child with identity RDI, and return how many fit,
/// which may be zero. Only a child whose output is captured has a standard
/// input, of `CHILD_INPUT_BYTES`; for another, the call returns
/// TASK_NOT_FOUND, and after TASK_CLOSE_INPUT it returns
/// TASK_INVALID_OPERATION. See docs/adr/kernel-terminal-input.md.
pub const TASK_WRITE_INPUT: u64 = 84;
/// End the standard input of the caller's child with identity RDI: once
/// its program has read what is left, its reads return zero bytes.
pub const TASK_CLOSE_INPUT: u64 = 85;
/// Move up to RSI bytes of this task's standard input to its memory at RDI
/// and return the count. The call waits while the input is empty and open,
/// and returns zero at its end. A task without a standard input gets
/// TASK_DENIED. See docs/adr/kernel-terminal-input.md.
pub const TASK_READ_INPUT: u64 = 86;
/// Start the installed package whose name is the RDX bits 15–0 bytes at RSI
/// in the domain in capability slot RDI, with the RDX bits 31–16 argument
/// bytes that follow the name. Only the resource manager's first task may,
/// with the spawn right; the child takes the domain's namespace and no
/// authority beyond what every child inherits. Return its task ID. See ADR
/// 0131.
pub const TASK_DOMAIN_SPAWN_PACKAGE: u64 = 87;
/// Return the next byte of console input, or TASK_EMPTY without waiting.
/// Only the resource manager's first task may. See ADR 0131.
pub const TASK_CONSOLE_POLL: u64 = 88;
/// Load (RDX = 0) or replace (RDX = 1) the desktop Terminal's saved command
/// history: RDI and RSI give a user buffer and its length, at most
/// `terminal::HISTORY_BYTES`. Load returns the byte count, zero when none is
/// saved. Only a task with the Terminal's VFS authority may call it
/// (docs/adr/gui-terminal-history.md).
pub const TASK_TERMINAL_HISTORY: u64 = 89;
pub const TERMINAL_HISTORY_LOAD: u64 = 0;
pub const TERMINAL_HISTORY_SAVE: u64 = 1;
/// Start the desktop server as a session leader and return its child id.
/// Only the desktop session's init may call it, and it may run one server
/// at a time (docs/adr/kernel-desktop-session-init.md).
pub const TASK_SPAWN_DESKTOP_SESSION: u64 = 90;
/// Standard input a child may hold before its parent's writes return less.
pub const CHILD_INPUT_BYTES: usize = 1024;
/// Device requests, for TASK_DOMAIN_IO: calls that reached the device.
pub const IO_REQUESTS: u64 = 0;
/// Sectors of 512 bytes moved by the device, for TASK_DOMAIN_IO.
pub const IO_SECTORS: u64 = 1;
/// Data blocks of the volume, for TASK_DOMAIN_DISK.
pub const DISK_BLOCKS: u64 = 0;
/// Records (files and directories) of the volume, for TASK_DOMAIN_DISK.
pub const DISK_RECORDS: u64 = 1;
/// Exit status requesting a fresh server from the desktop session's init.
pub const DESKTOP_EXIT_RETRY: u64 = 2;
/// Exit status of the desktop session's init when its server failed and
/// used up its restarts; the console then returns to its prompt.
pub const DESKTOP_EXIT_FAILED: u64 = 3;
/// Restarts the desktop session's init allows its server.
pub const DESKTOP_RESTART_LIMIT: u32 = 2;
/// Mailbox send right (ADR 0104).
pub const MAILBOX_SEND: u64 = 1;
/// Mailbox receive right (ADR 0104).
pub const MAILBOX_RECEIVE: u64 = 2;
pub const STAGE_BEGIN: u64 = 0;
pub const STAGE_WRITE: u64 = 1;
pub const STAGE_COMMIT: u64 = 2;
pub const STAGE_QUERY: u64 = 3;
pub const STAGE_QUEUE: u64 = 4;
pub const STAGE_APPLY: u64 = 5;
pub const STAGE_REQUIREMENTS_BYTES: usize =
    1 + crate::package::MAX_DEPENDENCIES * crate::package::DEPENDENCY_BYTES;
pub const MAX_STAGE_CHUNK: usize = 512;
pub const TCP_MAX_PAYLOAD: usize = 512;
pub const UDP_MAX_PAYLOAD: usize = 256;
pub const PACKAGE_LIST: u64 = 0;
pub const PACKAGE_INSTALL: u64 = 1;
pub const PACKAGE_REMOVE: u64 = 2;
pub const PACKAGE_UPDATE: u64 = 3;
pub const EXECUTABLE_HELLO: u64 = 1;
pub const EXECUTABLE_HEALTH: u64 = 2;
pub const EXECUTABLE_WORKER: u64 = 3;
pub const TASK_OK: u64 = 0;
pub const TASK_DENIED: u64 = 1;
pub const TASK_NOT_FOUND: u64 = 2;
pub const TASK_BUSY: u64 = 3;
pub const TASK_NO_MEMORY: u64 = 4;
pub const TASK_INVALID_OPERATION: u64 = 5;
pub const TASK_INVALID_EXECUTABLE: u64 = 6;
pub const TASK_CONSOLE_ERROR: u64 = 7;
pub const TASK_DISK_UNAVAILABLE: u64 = 8;
pub const TASK_DISK_IO_ERROR: u64 = 9;
pub const TASK_DISK_EMPTY: u64 = 10;
pub const TASK_DISK_INVALID: u64 = 11;
pub const TASK_BAD_ARGUMENT: u64 = 12;
pub const TASK_FILE_MISSING: u64 = 13;
pub const TASK_DIRECTORY_FULL: u64 = 14;
pub const TASK_INVALID_FILE_NAME: u64 = 15;
pub const TASK_FILE_TOO_LONG: u64 = 16;
pub const TASK_BUFFER_TOO_SMALL: u64 = 17;
pub const TASK_FILE_EXISTS: u64 = 18;
pub const TASK_INVALID_FILE_OFFSET: u64 = 19;
pub const TASK_PACKAGE_VERSION_NOT_NEWER: u64 = 20;
pub const TASK_PACKAGE_NOT_INSTALLED: u64 = 21;
pub const TASK_PACKAGE_DEPENDENCY_UNSATISFIED: u64 = 22;
pub const TASK_PACKAGE_DEPENDENCY_CYCLE: u64 = 23;
pub const TASK_PACKAGE_REQUIRED: u64 = 24;
pub const TASK_NETWORK_UNAVAILABLE: u64 = 25;
pub const TASK_NETWORK_TIMEOUT: u64 = 26;
pub const TASK_NETWORK_ERROR: u64 = 27;
pub const TASK_CONNECTION_RESET: u64 = 28;
pub const TASK_TCP_CLOSED: u64 = 29;
pub const TASK_PLATFORM_UNAVAILABLE: u64 = 30;
pub const TASK_VFS_READ_ONLY: u64 = 31;
pub const TASK_VFS_BAD_HANDLE: u64 = 32;
pub const TASK_VFS_NOT_DIRECTORY: u64 = 33;
pub const TASK_VFS_IS_DIRECTORY: u64 = 34;
pub const TASK_VFS_HANDLES_FULL: u64 = 35;
pub const TASK_VFS_CROSS_MOUNT: u64 = 36;
pub const TASK_VFS_NOT_EMPTY: u64 = 37;
/// TASK_CONSOLE_WRITE found a byte the console rejects and printed nothing.
pub const TASK_CONSOLE_INVALID_BYTE: u64 = 38;
/// The caller's domain, or a domain above it, would pass its limit of the
/// resource. When no unit is free outside other domains' unused guarantees,
/// memory requests return TASK_NO_MEMORY and kernel objects TASK_BUSY.
pub const TASK_OVER_LIMIT: u64 = 39;
/// A domain setting its parent cannot back, or below what is already held.
pub const TASK_OVERCOMMIT: u64 = 40;
/// A mailbox holds no value to receive (ADR 0104).
pub const TASK_EMPTY: u64 = 41;
pub const TASK_VFS_CREATE_FILE: u64 = 1;
pub const TASK_VFS_CREATE_DIRECTORY: u64 = 2;
pub const STORAGE_BEGIN: u64 = 0;
pub const STORAGE_APPEND: u64 = 1;
pub const STORAGE_COMMIT: u64 = 2;
pub const STORAGE_LOAD: u64 = 3;
pub const STORAGE_BYTE: u64 = 4;
pub const FILES_LIST: u64 = 5;
pub const FILES_NAME: u64 = 6;
pub const FILES_BEGIN: u64 = 7;
pub const FILES_WRITE: u64 = 8;
pub const FILES_READ: u64 = 9;
pub const FILES_REMOVE: u64 = 10;
pub const FILES_APPEND: u64 = 11;
pub const TASK_EXITED: u64 = 0;
pub const TASK_FAULTED: u64 = 1;
pub const TASK_FAILED: u64 = 2;
/// The child was cancelled with its domain.
pub const TASK_CANCELLED: u64 = 3;
pub const HELLO_EXIT_MARKER: u64 = 0x4e4f5648;
pub const CHILD_IPC_BASE: u64 = 1 << 32;
pub const CHILD_IPC_STRIDE: u64 = 4;
pub const CHILD_REQUEST_SEND: u64 = 0;
pub const CHILD_REPLY_RECEIVE: u64 = 1;
pub const CHILD_REQUEST_RECEIVE: u64 = 2;
pub const CHILD_REPLY_SEND: u64 = 3;
pub const CONSOLE_INVALID_BYTE: u64 = 2;
pub const CONSOLE_IO_ERROR: u64 = 3;

/// The byte a console write may print: a newline or printable ASCII. Every
/// other value is rejected with `CONSOLE_INVALID_BYTE`.
pub const fn console_byte(value: u64) -> Option<u8> {
    match value {
        0x0a | 0x20..=0x7e => Some(value as u8),
        _ => None,
    }
}
pub const DISPATCH: u64 = 0;
pub const RESTART: u64 = 1;
pub const START_ASYNC: u64 = 2;

pub const SEND_HANDLE: u64 = 0x10;
pub const RECEIVE_HANDLE: u64 = 0x20;
pub const REPLY_SEND_HANDLE: u64 = 0x30;
pub const REPLY_RECEIVE_HANDLE: u64 = 0x40;
pub const GENERATION_STRIDE: u64 = 0x100;
pub const SERVICE_HANDLE_STRIDE: u64 = 0x1000;

/// A byte range of a task's lower-half address space that a system call
/// names as a buffer (see docs/adr/kernel-user-buffers.md). Only its
/// arithmetic is checked here; the kernel checks the mappings and their
/// rights when it copies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UserRange {
    address: u64,
    length: usize,
}

impl UserRange {
    /// The range of `length` bytes at `address`, if it ends at or below
    /// `elf::USER_END`. An empty range must still name a user address.
    pub fn new(address: u64, length: usize) -> Option<Self> {
        let end = address.checked_add(u64::try_from(length).ok()?)?;
        (end <= crate::elf::USER_END && address < crate::elf::USER_END)
            .then_some(Self { address, length })
    }

    pub fn address(self) -> u64 {
        self.address
    }

    pub fn len(self) -> usize {
        self.length
    }

    pub fn is_empty(self) -> bool {
        self.length == 0
    }

    /// The first `length` bytes of the range.
    pub fn prefix(self, length: usize) -> Option<Self> {
        (length <= self.length).then_some(Self { length, ..self })
    }

    /// The range that starts `offset` bytes in.
    pub fn skip(self, offset: usize) -> Option<Self> {
        let length = self.length.checked_sub(offset)?;
        Some(Self {
            address: self.address + offset as u64,
            length,
        })
    }

    /// Split the range at page boundaries: each item is a page's address,
    /// the offset in that page and the bytes the range covers there.
    pub fn pages(self) -> impl Iterator<Item = (u64, usize, usize)> {
        let mut address = self.address;
        let end = self.address + self.length as u64;
        core::iter::from_fn(move || {
            if address >= end {
                return None;
            }
            let page = address & !(FRAME_SIZE - 1);
            let offset = (address - page) as usize;
            let length = (end.min(page + FRAME_SIZE) - address) as usize;
            address += length as u64;
            Some((page, offset, length))
        })
    }
}

/// Rounds of the domain supervisor's `compute` task: long enough for many
/// timer slices on QEMU (ADR 0112).
pub const COMPUTE_ROUNDS: u64 = 8_000_000;
/// `checksum(COMPUTE_ROUNDS)`, which a host test confirms. Evaluating it in
/// a constant would take the compiler too long.
pub const COMPUTED: u64 = 0x051a_a2a4_f878_8ef1;

/// An xorshift sequence folded into a checksum over `rounds` rounds, with
/// no system call, so that its time runs on whichever CPU runs the task.
pub fn checksum(rounds: u64) -> u64 {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut sum: u64 = 0;
    for _ in 0..rounds {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        sum = sum.wrapping_add(state).rotate_left(1);
    }
    sum
}

/// Manager leader only. RDI is a root or direct tenant capability, RSI
/// points to MANAGER_WORDS little-endian words, RDX is a pending child ID
/// (zero for updates). See ADR 0133.
pub const TASK_MANAGER_COMMIT: u64 = 91;
pub const MANAGER_WORDS: usize = 16;
/// Defer this manager package until TASK_MANAGER_COMMIT.
pub const MANAGER_PENDING: u64 = 1 << 63;
