.section .text.nova_x86,"ax"
.global nova_load_descriptor_tables
nova_load_descriptor_tables:
    lgdt [rdi]
    push 0x08
    lea rax, [rip + .Lreload_cs]
    push rax
    retfq
.Lreload_cs:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov ax, {tss_selector}
    ltr ax
    lidt [rsi]
    ret

.global nova_switch_address_space
nova_switch_address_space:
    mov rsp, rsi
    mov cr3, rdi
    xor ebp, ebp
    mov rsi, rcx
    call rdx
    ud2

.global nova_probe_instruction_fetch
nova_probe_instruction_fetch:
    jmp rdi

.global nova_probe_double_fault
nova_probe_double_fault:
    mov rsp, rdi
    // Page fault on the guard. Delivering #PF needs that same absent stack.
    mov al, byte ptr [rsp - 8]
    ud2

.global nova_enter_user
nova_enter_user:
    mov cr3, rdi
    push {user_data}
    push rdx
    push 2
    push {user_code}
    push rsi
    mov rdi, rcx
    xor eax, eax
    xor ebx, ebx
    xor ecx, ecx
    xor edx, edx
    xor esi, esi
    xor ebp, ebp
    xor r8d, r8d
    xor r9d, r9d
    xor r10d, r10d
    xor r11d, r11d
    xor r12d, r12d
    xor r13d, r13d
    xor r14d, r14d
    xor r15d, r15d
    iretq

.global nova_user_exit_stub
nova_user_exit_stub:
    push 0
    push {user_exit}
    jmp .Lexception_common

.global nova_user_ipc_stub
nova_user_ipc_stub:
    // The five CPU slots leave RSP at 8 modulo 16. Seven pushes align the call.
    // The C reply occupies RAX and RDX. Preserve every other caller-saved register.
    push rcx
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    lea r8, [rsp + 56]
    mov rcx, [r8 + 8]
    mov rdx, rsi
    mov rsi, rdi
    mov rdi, rax
    cld
    call nova_ipc_handler
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rcx
    iretq

.global nova_run_service_stub
nova_run_service_stub:
    // The 15 saved registers and five hardware slots align the Rust call.
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    cld
    mov rdi, rsp
    call nova_run_service_handler
.Lrestore_user_context:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    iretq

.global nova_resume_user
nova_resume_user:
    mov cr3, rdi
    sub rsp, {context_words} * 8
    mov rdi, rsp
    mov ecx, {context_words}
    cld
    rep movsq
    jmp .Lrestore_user_context

.macro EXCEPTION vector, error=0
.Lexception_\vector:
    .if \error == 0
        push 0
    .endif
    push \vector
    jmp .Lexception_common
.endm

.irp vector,0,1,2,3,4,5,6,7,9,15,16,18,19,20,22,23,24,25,26,27,28,31
    EXCEPTION \vector
.endr
.irp vector,8,10,11,12,13,14,17,21,29,30
    EXCEPTION \vector, 1
.endr

.Lexception_common:
    mov rdi, [rsp]
    mov rsi, [rsp + 8]
    mov rdx, [rsp + 16]
    mov rcx, rsp
    mov r8, [rsp + 24]
    mov r9, rax
    and rsp, -16
    cld
    call nova_exception_handler
    ud2

.section .rodata.nova_exception_stubs,"a"
.balign 8
.global nova_exception_stubs
nova_exception_stubs:
.macro STUB_ADDRESS vector
    .quad .Lexception_\vector
.endm
.irp vector,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    STUB_ADDRESS \vector
.endr
