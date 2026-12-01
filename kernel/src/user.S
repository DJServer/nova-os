.section .user.text,"ax"
.macro IPC operation, handle, status, value=0
    mov eax, \operation
    mov edi, \handle
    movabs rsi, \value
    int {user_ipc}
    cmp rax, \status
    jne .Luser_failure
.endm

.if {kernel_read}
    movabs rax, 0xffffffff80000000
    mov al, byte ptr [rax]
.else
    cmp dword ptr [rsp - 4], 0
    jne .Luser_failure
    cmp edi, 1
    jne .Lsecond_task
    mov r11d, 0x13572468
    IPC {send}, {receive_handle}, {denied}, 9
    IPC {send}, {send_handle}, {ok}, {message}
    IPC {receive}, {send_handle}, {denied}
    IPC {send}, {send_handle}, {full}, 9
    cmp r11d, 0x13572468
    jne .Luser_failure
    mov dword ptr [rsp - 4], 0x4e4f5641
    mov eax, dword ptr [rsp - 4]
    jmp .Luser_exit
.Lsecond_task:
    IPC {receive}, {send_handle}, {denied}
    IPC {send}, {receive_handle}, {denied}, 9
    IPC {receive}, {receive_handle}, {ok}
    movabs rcx, {message}
    cmp rdx, rcx
    jne .Luser_failure
    IPC {receive}, {receive_handle}, {closed}
    mov dword ptr [rsp - 4], 0x4e4f5642
    mov eax, dword ptr [rsp - 4]
.endif
.Luser_exit:
    int 0x80
.Luser_failure:
    ud2
