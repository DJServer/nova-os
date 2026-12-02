.section .user.text,"ax"
.macro IPC operation, handle, status, value=0
    movabs rsi, \value
    IPC_REGISTER \operation, \handle, \status
.endm

.macro IPC_REGISTER operation, handle, status
    mov eax, \operation
    mov edi, \handle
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
    IPC {send}, {send_handle}, {ok}, {request}
    IPC {receive}, {send_handle}, {denied}
    IPC {send}, {send_handle}, {full}, 9
    IPC {send}, {reply_send_handle}, {denied}, 9
    IPC {receive}, {reply_receive_handle}, {empty}
    mov dword ptr [rsp - 4], 0x4e4f5641
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp r11d, 0x13572468
    jne .Luser_failure
    cmp dword ptr [rsp - 4], 0x4e4f5641
    jne .Luser_failure
.if {service_fault}
    IPC {receive}, {reply_receive_handle}, {closed}
.else
    IPC {receive}, {reply_receive_handle}, {ok}
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {closed}
.endif
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    mov eax, dword ptr [rsp - 4]
    jmp .Luser_exit
.Lsecond_task:
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    IPC {receive}, {send_handle}, {denied}
    IPC {send}, {receive_handle}, {denied}, 9
    IPC {receive}, {receive_handle}, {ok}
.if {service_fault}
    ud2
.else
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
    mov dword ptr [rsp - 4], 0x4e4f5642
    mov eax, dword ptr [rsp - 4]
.endif
.endif
.Luser_exit:
    int 0x80
.Luser_failure:
    ud2
