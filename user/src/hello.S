.section .text.entry,"ax"
.fill 32, 1, 0xcc
.global _start
_start:
.if {launch_fault}
    ud2
.endif
    cmp byte ptr [rip + .Linitialized], 0x5a
    jne .Lfailure
    cmp byte ptr [rip + .Lzeroed], 0
    jne .Lfailure
    mov byte ptr [rip + .Lzeroed], 1

    mov eax, {send}
    mov edi, {send_handle}
    int {user_ipc}
    cmp eax, {denied}
    jne .Lfailure

    mov eax, {task_spawn}
    mov edi, {hello_executable}
    int {task_control}
    cmp eax, {task_denied}
    jne .Lfailure
    mov eax, {task_wait}
    int {task_control}
    cmp eax, {task_denied}
    jne .Lfailure
    mov eax, {start_async}
    int {run_service}
    cmp eax, {denied}
    jne .Lfailure

    mov edi, 0x1b
    int {console}
    cmp eax, {invalid_byte}
    jne .Lfailure
    mov edi, 0x141
    int {console}
    cmp eax, {invalid_byte}
    jne .Lfailure

    lea rbx, [rip + .Lmessage]
.Lprint:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz .Ldone
    int {console}
    test eax, eax
    jne .Lfailure
    inc rbx
    jmp .Lprint
.Ldone:
    mov eax, {exit_marker}
    int {user_exit}
.Lfailure:
    ud2

.Lmessage: .asciz "Hello from NovaOS user space!\n"
.section .data.user,"aw"
.Linitialized: .byte 0x5a
.section .bss.user,"aw",@nobits
.Lzeroed: .zero 1
