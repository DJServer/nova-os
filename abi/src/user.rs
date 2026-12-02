use crate::FRAME_SIZE;

pub const TEXT_BASE: u64 = 0x40_0000;
pub const DATA_BASE: u64 = TEXT_BASE + FRAME_SIZE;
pub const STACK_BASE: u64 = DATA_BASE + 2 * FRAME_SIZE;
pub const STACK_TOP: u64 = STACK_BASE + FRAME_SIZE;

pub const EXIT_VECTOR: u64 = 0x80;
pub const IPC_VECTOR: u64 = 0x81;
pub const RUN_SERVICE_VECTOR: u64 = 0x82;
pub const CONSOLE_WRITE_VECTOR: u64 = 0x83;
pub const TASK_CONTROL_VECTOR: u64 = 0x84;
pub const INCREMENT_MODE: u64 = 1;
pub const LAUNCHER_MODE: u64 = 2;
pub const TASK_SPAWN: u64 = 0;
pub const TASK_WAIT: u64 = 1;
pub const EXECUTABLE_HELLO: u64 = 1;
pub const TASK_OK: u64 = 0;
pub const TASK_DENIED: u64 = 1;
pub const TASK_NOT_FOUND: u64 = 2;
pub const TASK_BUSY: u64 = 3;
pub const TASK_NO_MEMORY: u64 = 4;
pub const TASK_INVALID_OPERATION: u64 = 5;
pub const TASK_EXITED: u64 = 0;
pub const TASK_FAULTED: u64 = 1;
pub const HELLO_EXIT_MARKER: u64 = 0x4e4f5648;
pub const CONSOLE_INVALID_BYTE: u64 = 2;
pub const CONSOLE_IO_ERROR: u64 = 3;
pub const DISPATCH: u64 = 0;
pub const RESTART: u64 = 1;
pub const START_ASYNC: u64 = 2;

pub const SEND_HANDLE: u64 = 0x10;
pub const RECEIVE_HANDLE: u64 = 0x20;
pub const REPLY_SEND_HANDLE: u64 = 0x30;
pub const REPLY_RECEIVE_HANDLE: u64 = 0x40;
pub const GENERATION_STRIDE: u64 = 0x100;
pub const SERVICE_HANDLE_STRIDE: u64 = 0x1000;
