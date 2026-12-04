#![no_std]
#![no_main]

use nova_abi::{args, ramfs, storage::installed, user};

core::arch::global_asm!(
    include_str!("shell.S"),
    control = const user::TASK_CONTROL_VECTOR,
    console = const user::CONSOLE_WRITE_VECTOR,
    exit = const user::EXIT_VECTOR,
    read_console = const user::TASK_READ_CONSOLE,
    file_name = const user::TASK_FILE_NAME,
    console_error = const user::TASK_CONSOLE_ERROR,
    storage = const user::TASK_STORAGE,
    storage_begin = const user::STORAGE_BEGIN,
    storage_append = const user::STORAGE_APPEND,
    storage_commit = const user::STORAGE_COMMIT,
    storage_load = const user::STORAGE_LOAD,
    storage_byte = const user::STORAGE_BYTE,
    files_list = const user::FILES_LIST,
    files_name = const user::FILES_NAME,
    files_begin = const user::FILES_BEGIN,
    files_write = const user::FILES_WRITE,
    files_read = const user::FILES_READ,
    files_remove = const user::FILES_REMOVE,
    files_append = const user::FILES_APPEND,
    disk_unavailable = const user::TASK_DISK_UNAVAILABLE,
    disk_empty = const user::TASK_DISK_EMPTY,
    disk_invalid = const user::TASK_DISK_INVALID,
    file_missing = const user::TASK_FILE_MISSING,
    directory_full = const user::TASK_DIRECTORY_FULL,
    invalid_file_name = const user::TASK_INVALID_FILE_NAME,
    file_too_long = const user::TASK_FILE_TOO_LONG,
    bad_argument = const user::TASK_BAD_ARGUMENT,
    spawn = const user::TASK_SPAWN,
    spawn_args = const user::TASK_SPAWN_ARGS,
    spawn_disk = const user::TASK_SPAWN_DISK,
    spawn_package = const user::TASK_SPAWN_PACKAGE,
    package = const user::TASK_PACKAGE,
    package_list = const user::PACKAGE_LIST,
    package_install = const user::PACKAGE_INSTALL,
    package_remove = const user::PACKAGE_REMOVE,
    package_update = const user::PACKAGE_UPDATE,
    package_not_installed = const user::TASK_PACKAGE_NOT_INSTALLED,
    package_version_not_newer = const user::TASK_PACKAGE_VERSION_NOT_NEWER,
    package_dependency_unsatisfied = const user::TASK_PACKAGE_DEPENDENCY_UNSATISFIED,
    package_dependency_cycle = const user::TASK_PACKAGE_DEPENDENCY_CYCLE,
    package_required = const user::TASK_PACKAGE_REQUIRED,
    package_list_bytes = const installed::MAX_LIST_BYTES,
    file_exists = const user::TASK_FILE_EXISTS,
    disk_packet_bytes = const (args::MAX_ARGUMENT_BYTES + ramfs::MAX_NAME),
    spawn_writer = const user::TASK_SPAWN_FILE_WRITER,
    spawn_udp = const user::TASK_SPAWN_UDP,
    spawn_tcp = const user::TASK_SPAWN_TCP,
    argument_bytes = const args::MAX_ARGUMENT_BYTES,
    wait = const user::TASK_WAIT_DETAIL,
    exited = const user::TASK_EXITED,
    failed = const user::TASK_FAILED,
    faulted = const user::TASK_FAULTED,
    invalid_executable = const user::TASK_INVALID_EXECUTABLE,
    file_limit = const ramfs::MAX_FILES,
    name_limit = const ramfs::MAX_NAME,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid opcode terminates only the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
