#![no_std]
#![no_main]

use nova_abi::user;

core::arch::global_asm!(
    r#"
    .section .text.entry,"ax"
    .global _start
    _start:
    .if {fault}
        # First launch raises #UD. The next reports a status with high bits set.
        cmp rdi, 2
        je .Lfailed
        movabs rax, 0xfedcba9876543210
        int {exit}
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
    .section .data.user,"aw"
    .Linitialized: .byte 0x5a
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
