#![no_std]
#![no_main]

use nova_abi::user;

#[cfg(feature = "shell-app-fault-probe")]
mod file_demo;
#[cfg(feature = "shell-app-fault-probe")]
mod fs_demo;
#[cfg(feature = "shell-app-fault-probe")]
mod heap_demo;
#[cfg(feature = "shell-app-fault-probe")]
mod list_demo;

core::arch::global_asm!(
    r#"
    .section .text.entry,"ax"
    .global _start
    _start:
    .if {fault}
        jmp .Lextended
    .endif
    .if {flood}
        mov rdi, rsp
        call nova_desktop_probe
        ud2
    .endif
        cmp byte ptr [rip + .Linitialized], 0x5a
        jne .Lfailed
        mov eax, {read_console}
        int {control}
        cmp eax, {denied}
        jne .Lfailed
        mov eax, {file_name}
        mov edi, 1
        xor esi, esi
        int {control}
        cmp eax, {denied}
        jne .Lfailed
        mov eax, {storage}
        mov edi, {load}
        int {control}
        cmp eax, {denied}
        jne .Lfailed
        lea rbx, [rip + .Lmessage]
    .Lprint:
        movzx edi, byte ptr [rbx]
        test edi, edi
        jz .Lexit
        int {write_console}
        test eax, eax
        jne .Lfailed
        inc rbx
        jmp .Lprint
    .Lexit:
        xor eax, eax
        int {exit}
    .Lfailed:
        ud2
    .Lmessage: .asciz "Hello from a RAM filesystem program!\n"
    .if {fault}
        .org 65536
    .Lextended:
        cmp byte ptr [rip + .Lreadonly], 0x3c
        jne .Lbad_mapping
        cmp byte ptr [rip + .Lsecond_page], 0xa5
        jne .Lbad_mapping
        cmp byte ptr [rip + .Lzero_page], 0
        jne .Lbad_mapping
        mov byte ptr [rip + .Lzero_page], 0x7f
        test rsi, rsi
        jnz .Largv_probe
        cmp rdi, 2
        je .Linvalid_opcode
        cmp rdi, 4
        je .Lwrite_text
        cmp rdi, 5
        je .Lexecute_data
        cmp rdi, 6
        je .Lwrite_readonly
        cmp rdi, 7
        jae .Lheap_probe
        xor eax, eax
        cmp rdi, 3
        jne .Lfinish
        movabs rax, 0xfedcba9876543210
    .Lfinish:
        int {exit}
        ud2
    .Lbad_mapping:
        mov eax, 99
        int {exit}
    .Linvalid_opcode:
        ud2
    .Lwrite_text:
        mov byte ptr [rip + .Lextended], 0x90
        jmp .Lbad_mapping
    .Lexecute_data:
        lea rax, [rip + .Lsecond_page]
        jmp rax
    .Lwrite_readonly:
        mov byte ptr [rip + .Lreadonly], 0x90
        jmp .Lbad_mapping

    .Largv_probe:
        mov rdi, rsp
        call nova_runtime_probe
        ud2

    .Lheap_probe:
        mov r12, rdi
        mov eax, {heap_grow}
        xor edi, edi
        int {control}
        test eax, eax
        jne .Lbad_mapping
        mov r14, rdx
        mov eax, {heap_grow}
        mov edi, 1
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r14
        jne .Lbad_mapping
        cmp qword ptr [r14], 0
        jne .Lbad_mapping
        mov byte ptr [r14], 0xc3
        cmp r12, 8
        je .Lexecute_heap
        cmp r12, 9
        je .Lread_unmapped_heap
        cmp r12, 10
        je .Lread_released_heap
        mov eax, {heap_grow}
        mov edi, {heap_max}
        int {control}
        cmp eax, {bad_argument}
        jne .Lbad_mapping
        test rdx, rdx
        jne .Lbad_mapping
        mov eax, {heap_grow}
        mov edi, 2
        int {control}
        test eax, eax
        jne .Lbad_mapping
        lea r15, [r14 + 4096]
        cmp rdx, r15
        jne .Lbad_mapping
        cmp qword ptr [r15], 0
        jne .Lbad_mapping
        cmp byte ptr [r14 + 12287], 0
        jne .Lbad_mapping
        mov byte ptr [r14 + 12287], 0x5a

        mov eax, {heap_shrink}
        mov edi, 4
        int {control}
        cmp eax, {bad_argument}
        jne .Lbad_mapping
        test rdx, rdx
        jne .Lbad_mapping
        cmp byte ptr [r14 + 12287], 0x5a
        jne .Lbad_mapping

        mov eax, {heap_shrink}
        xor edi, edi
        int {control}
        test eax, eax
        jne .Lbad_mapping
        lea rbx, [r14 + 12288]
        cmp rdx, rbx
        jne .Lbad_mapping

        mov eax, {heap_shrink}
        mov edi, 2
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r15
        jne .Lbad_mapping
        cmp byte ptr [r14], 0xc3
        jne .Lbad_mapping

        mov eax, {heap_grow}
        mov edi, 2
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r15
        jne .Lbad_mapping
        cmp byte ptr [r14 + 12287], 0
        jne .Lbad_mapping

        mov eax, {heap_shrink}
        mov edi, 3
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r14
        jne .Lbad_mapping
        mov eax, {heap_grow}
        mov edi, 1
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r14
        jne .Lbad_mapping
        cmp qword ptr [r14], 0
        jne .Lbad_mapping
        xor eax, eax
        int {exit}
        ud2
    .Lexecute_heap:
        jmp r14
    .Lread_unmapped_heap:
        mov al, byte ptr [r14 + 4096]
        jmp .Lbad_mapping
    .Lread_released_heap:
        mov eax, {heap_shrink}
        mov edi, 1
        int {control}
        test eax, eax
        jne .Lbad_mapping
        cmp rdx, r14
        jne .Lbad_mapping
        mov al, byte ptr [r14]
        jmp .Lbad_mapping
    .endif
    .section .data.user,"aw"
    .Linitialized: .byte 0x5a
    .if {fault}
        .org 4096
    .Lsecond_page: .byte 0xa5
        .section .bss.user,"aw",@nobits
        .zero 4095
    .Lzero_page: .zero 1
        .section .rodata.probe,"a"
    .Lreadonly: .byte 0x3c
    .endif
    "#,
    fault = const cfg!(feature = "shell-app-fault-probe") as u8,
    flood = const cfg!(feature = "desktop-fault-probe") as u8,
    control = const user::TASK_CONTROL_VECTOR,
    read_console = const user::TASK_READ_CONSOLE,
    file_name = const user::TASK_FILE_NAME,
    storage = const user::TASK_STORAGE,
    load = const user::STORAGE_LOAD,
    denied = const user::TASK_DENIED,
    write_console = const user::CONSOLE_WRITE_VECTOR,
    exit = const user::EXIT_VECTOR,
    heap_grow = const user::TASK_HEAP_GROW,
    heap_shrink = const user::TASK_HEAP_SHRINK,
    heap_max = const user::HEAP_REGION_PAGES,
    bad_argument = const user::TASK_BAD_ARGUMENT,
);

/// The desktop probe image's hello: `flood` prints more output than a
/// Terminal's buffer holds, so its writes wait for the Terminal to read
/// them (docs/adr/kernel-session-parents.md).
#[cfg(feature = "desktop-fault-probe")]
#[unsafe(no_mangle)]
unsafe extern "C" fn nova_desktop_probe(stack: u64, argv: u64) -> ! {
    // SAFETY: The entry stub forwards the original stack pointer and RSI.
    unsafe { nova_user::process::start(stack, argv, desktop_probe) }
}

#[cfg(feature = "desktop-fault-probe")]
fn desktop_probe(args: nova_user::process::Args<'_>) -> u64 {
    use core::fmt::Write;
    use nova_user::console::{self, Console};

    // What the Terminal runs may not spawn, nor make a parent's calls.
    let parent_calls = [
        user::TASK_SPAWN_ARGS,
        user::TASK_SPAWN_PACKAGE,
        user::TASK_WAIT_DETAIL,
        user::TASK_READ_OUTPUT,
        user::TASK_WRITE_INPUT,
        user::TASK_CLOSE_INPUT,
        user::TASK_CANCEL,
        user::TASK_FILE_NAME,
        user::TASK_READ_CONSOLE,
        user::TASK_STORAGE,
    ];
    if !parent_calls.into_iter().all(denied) {
        return 96;
    }
    let mut history = [0; nova_abi::terminal::HISTORY_BYTES];
    if nova_user::display::load_history(&mut history) != Err(user::TASK_DENIED)
        || nova_user::display::save_history(&[]) != Err(user::TASK_DENIED)
        || nova_user::vfs::Handle::open("/data/system/terminal-history", nova_user::vfs::READ).err()
            != Some(nova_user::vfs::Error::Denied)
    {
        return 97;
    }
    match args.arguments() {
        // Answer each line of standard input until `quit` or its end.
        ["read"] => {
            let mut line = [0_u8; 64];
            let mut length = 0;
            let mut byte = [0_u8; 1];
            loop {
                match console::read(&mut byte) {
                    Ok(0) => return u64::from(console::write("end of input\n").is_err()),
                    Ok(_) if byte[0] == b'\n' => {
                        let text = core::str::from_utf8(&line[..length]).unwrap_or("?");
                        if text == "quit" {
                            return u64::from(console::write("bye\n").is_err());
                        }
                        if writeln!(Console, "got: {text}").is_err() {
                            return 95;
                        }
                        length = 0;
                    }
                    Ok(_) if length < line.len() => {
                        line[length] = byte[0];
                        length += 1;
                    }
                    Ok(_) => {}
                    Err(_) => return 94,
                }
            }
        }
        ["flood"] => {
            const PATTERN: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWX";
            for number in 0..FLOOD_LINES {
                if writeln!(Console, "Line {number:03}: {PATTERN}").is_err() {
                    return 95;
                }
            }
            0
        }
        _ => u64::from(console::write("Hello from a RAM filesystem program!\n").is_err()),
    }
}

/// Whether the kernel refuses task-control call `operation` of this task.
#[cfg(feature = "desktop-fault-probe")]
fn denied(operation: u64) -> bool {
    let status: u64;
    // SAFETY: Task control takes the operation in RAX and plain arguments in
    // RDI, RSI and RDX, which it may overwrite with its reply.
    unsafe {
        core::arch::asm!(
            "int {vector}",
            vector = const user::TASK_CONTROL_VECTOR,
            inlateout("rax") operation => status,
            inlateout("rdi") 1_u64 => _,
            inlateout("rsi") 0_u64 => _,
            inlateout("rdx") 0_u64 => _,
            options(nostack),
        );
    }
    status == user::TASK_DENIED
}

/// Lines of 71 bytes that `hello flood` prints.
#[cfg(feature = "desktop-fault-probe")]
const FLOOD_LINES: usize = 100;

#[cfg(feature = "shell-app-fault-probe")]
#[unsafe(no_mangle)]
unsafe extern "C" fn nova_runtime_probe(stack: u64, argv: u64) -> ! {
    // SAFETY: The probe entry stub forwards the original stack pointer and RSI.
    unsafe { nova_user::process::start(stack, argv, runtime_demo) }
}

#[cfg(feature = "shell-app-fault-probe")]
fn runtime_demo(args: nova_user::process::Args<'_>) -> u64 {
    use core::fmt::Write;
    use nova_user::console::{self, Console, Error};

    match args.arguments() {
        ["heap"] => heap_demo::nova_heap_demo(),
        // Milestone 089: long lines that must reach the console whole.
        ["lines"] => {
            const PATTERN: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWX";
            for number in 0..64 {
                if writeln!(Console, "Line {number:02}: {PATTERN}").is_err() {
                    return 95;
                }
            }
            // A piece with a rejected byte prints none of its bytes.
            if console::write("Unprinted prefix\u{1}\n") != Err(Error::InvalidByte) {
                return 96;
            }
            u64::from(console::write("Invalid text was refused whole.\n").is_err())
        }
        ["file", name] => file_demo::show(name),
        ["list-files"] => list_demo::show(),
        ["read-range", name] => {
            use nova_user::files;
            let mut output = [0xa5; 8];
            if files::read_at(name, 7, &mut output) != Ok(4)
                || output != [b'f', b'i', b'l', b'e', 0xa5, 0xa5, 0xa5, 0xa5]
            {
                return 94;
            }
            let before = output;
            if files::read_at(name, 11, &mut output) != Ok(0)
                || files::read_at(name, u64::MAX, &mut output) != Ok(0)
                || files::read_at(name, 0, &mut []) != Ok(0)
                || output != before
            {
                return 93;
            }
            u64::from(console::write("Partial reads and EOF verified.\n").is_err())
        }
        ["chunk-limit", name] => {
            use nova_user::files::{self, MAX_FILE_READ_CHUNK};
            let mut output = [0xa5; MAX_FILE_READ_CHUNK + 1];
            if files::read_at(name, 128, &mut output) != Ok(MAX_FILE_READ_CHUNK)
                || !output[..MAX_FILE_READ_CHUNK]
                    .iter()
                    .all(|&byte| byte == b'Z')
                || output[MAX_FILE_READ_CHUNK] != 0xa5
            {
                return 92;
            }
            u64::from(console::write("Read capped at one chunk.\n").is_err())
        }
        ["rename" | "remove" | "patch", ..] => fs_demo::run(args.arguments()),
        ["write-file", name] => write_probe(name, "First child value"),
        ["large-file", name] => {
            const LARGE_TEXT: &str = match core::str::from_utf8(&[b'Z'; 1200]) {
                Ok(text) => text,
                Err(_) => unreachable!(),
            };
            write_probe(name, LARGE_TEXT)
        }
        ["save-max-file", name] => save_max_file(name),
        ["rewrite-file", name] => write_probe(name, "Replaced by child\nStill here after reboot"),
        ["bad-write", name] => {
            use nova_user::files::{self, FileError};
            if files::write(name, "invalid\ttext") != Err(FileError::InvalidRequest) {
                return 96;
            }
            u64::from(console::write("Invalid write rejected.\n").is_err())
        }
        ["fail-writer"] => panic!("retire a writable child"),
        ["small-file", name] => {
            use nova_user::files::{self, ReadError};
            let mut output = [0xa5; 1];
            if files::read(name, &mut output) != Err(ReadError::BufferTooSmall) || output != [0xa5]
            {
                return 97;
            }
            u64::from(console::write("Short buffer rejected.\n").is_err())
        }
        [left, right] => {
            let Some(program) = args.program_name() else {
                return 99;
            };
            if console::write("\0") != Err(Error::InvalidByte) {
                return 98;
            }
            u64::from(writeln!(Console, "{program}|{left}|{right}").is_err())
        }
        _ => 99,
    }
}

#[cfg(feature = "shell-app-fault-probe")]
fn save_max_file(name: &str) -> u64 {
    use nova_user::{
        console,
        files::{self, FileError, MAX_FILE_WRITE_CHUNK, MAX_SAVED_FILE_TEXT},
    };

    for offset in (0..MAX_SAVED_FILE_TEXT).step_by(MAX_FILE_WRITE_CHUNK) {
        let letter = b'A' + (offset / MAX_FILE_WRITE_CHUNK) as u8;
        let bytes = [letter; MAX_FILE_WRITE_CHUNK];
        let text = core::str::from_utf8(&bytes).expect("ASCII test payload");
        let result = if offset == 0 {
            files::write(name, text)
        } else {
            files::write_at(name, offset as u64, text)
        };
        if result.is_err() {
            return 90;
        }
    }
    if files::write_at(name, MAX_SAVED_FILE_TEXT as u64, "!") != Err(FileError::TooLong) {
        return 91;
    }
    u64::from(console::write("Full file saved and size limit verified.\n").is_err())
}

#[cfg(feature = "shell-app-fault-probe")]
fn write_probe(name: &str, text: &str) -> u64 {
    use nova_user::{
        console,
        files::{self, FileError},
    };
    match files::write(name, text) {
        Ok(()) => u64::from(console::write("Written by child.\n").is_err()),
        Err(FileError::Denied) => {
            let _ = console::write("File write access denied.\n");
            1
        }
        Err(_) => 95,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid opcode terminates only the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
