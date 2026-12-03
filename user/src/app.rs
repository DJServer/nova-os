#![no_std]
#![no_main]

use nova_abi::user;

core::arch::global_asm!(
    r#"
    .section .text.entry,"ax"
    .global _start
    _start:
    .if {fault}
        jmp .Lextended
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
        cmp rdi, 2
        je .Linvalid_opcode
        cmp rdi, 4
        je .Lwrite_text
        cmp rdi, 5
        je .Lexecute_data
        cmp rdi, 6
        je .Lwrite_readonly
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
    control = const user::TASK_CONTROL_VECTOR,
    read_console = const user::TASK_READ_CONSOLE,
    file_name = const user::TASK_FILE_NAME,
    storage = const user::TASK_STORAGE,
    load = const user::STORAGE_LOAD,
    denied = const user::TASK_DENIED,
    write_console = const user::CONSOLE_WRITE_VECTOR,
    exit = const user::EXIT_VECTOR,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: An invalid opcode terminates only the current user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
