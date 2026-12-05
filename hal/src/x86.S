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

.global nova_ap_stop
nova_ap_stop:
    cli
.Lap_stop:
    hlt
    jmp .Lap_stop

.global nova_ap_probe_guard
nova_ap_probe_guard:
    xor eax, eax
.Lap_guard_read:
    cmp byte ptr [rdi], 0
.Lap_guard_return:
    ret

.global nova_ap_guard_fault
nova_ap_guard_fault:
    // IST1 contains the error code and the hardware frame. Resume only the
    // deliberate supervisor read of a non-present guard page.
    lea rax, [rip + .Lap_guard_read]
    cmp [rsp + 8], rax
    jne nova_ap_stop
    cmp qword ptr [rsp], 0
    jne nova_ap_stop
    mov rax, cr2
    cmp rax, rdi
    jne nova_ap_stop
    lea rax, [rip + .Lap_guard_return]
    mov [rsp + 8], rax
    mov rax, rsp
    add rsp, 8
    iretq

.global nova_probe_instruction_fetch
nova_probe_instruction_fetch:
    jmp rdi

.global nova_probe_double_fault
nova_probe_double_fault:
    mov rsp, rdi
    // Page fault on the guard. Delivering #PF needs that same absent stack.
    mov al, byte ptr [rsp - 8]
    ud2

.global nova_user_exit_stub
nova_user_exit_stub:
    push 0
    push {user_exit}
    jmp .Lexception_common

.macro CALL_WITH_CONTEXT handler, user=0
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
    .if \user
        sub rsp, {fx_state_size}
        // Initialize bytes FXSAVE64 leaves untouched before Rust copies the frame.
        mov rdi, rsp
        xor eax, eax
        mov ecx, {fx_state_size} / 8
        rep stosq
        fxsave64 [rsp]
    .endif
    mov rdi, rsp
    call \handler
.endm

.global nova_ap_wake_stub
nova_ap_wake_stub:
    CALL_WITH_CONTEXT nova_ap_wake_handler
    jmp .Lrestore_registers

.global nova_ap_timer_stub
nova_ap_timer_stub:
    CALL_WITH_CONTEXT nova_ap_timer_handler
    jmp .Lrestore_registers

.global nova_ap_tlb_stub
nova_ap_tlb_stub:
    CALL_WITH_CONTEXT nova_ap_tlb_handler
    jmp .Lrestore_registers

.global nova_ap_spurious_stub
nova_ap_spurious_stub:
    iretq

.global nova_timer_stub
nova_timer_stub:
    CALL_WITH_CONTEXT nova_timer_handler, 1
    jmp .Lrestore_user_context

.global nova_spurious_pic_stub
nova_spurious_pic_stub:
    // This is the master PIC's spurious IRQ7. Its in-service bit is already clear.
    iretq

.global nova_user_ipc_stub
nova_user_ipc_stub:
    CALL_WITH_CONTEXT nova_ipc_handler, 1
    jmp .Lrestore_user_context

.global nova_run_service_stub
nova_run_service_stub:
    CALL_WITH_CONTEXT nova_run_service_handler, 1
    jmp .Lrestore_user_context

.global nova_console_write_stub
nova_console_write_stub:
    CALL_WITH_CONTEXT nova_console_write_handler, 1
    jmp .Lrestore_user_context

.global nova_task_control_stub
nova_task_control_stub:
    CALL_WITH_CONTEXT nova_task_control_handler, 1
.Lrestore_user_context:
    // Clear x87 pointers on CPUs that leave them unchanged when restoring
    // an image with no pending x87 exception.
    fninit
    fxrstor64 [rsp]
    add rsp, {fx_state_size}
.Lrestore_registers:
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
    mov rsi, rdi
    and rsp, -16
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
