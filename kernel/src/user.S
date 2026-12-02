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
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp r11d, 0x13572468
    jne .Luser_failure
    cmp dword ptr [rsp - 4], 0x4e4f5641
    jne .Luser_failure
.if {service_fault} || {service_restart}
    IPC {receive}, {reply_receive_handle}, {closed}
.else
    IPC {receive}, {reply_receive_handle}, {ok}
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {closed}
.endif
.if {service_restart}
    mov eax, {restart}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp rdx, 2
    jne .Luser_failure
    IPC {send}, {send_handle}, {denied}, 9
    IPC {receive}, {reply_receive_handle}, {denied}
    IPC {receive}, {reply_receive_handle} + {generation_stride}, {empty}
    IPC {send}, {send_handle} + {generation_stride}, {ok}, {retry_request}
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp r11d, 0x13572468
    jne .Luser_failure
    cmp dword ptr [rsp - 4], 0x4e4f5641
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle} + {generation_stride}, {ok}
    cmp rdx, {retry_reply}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle} + {generation_stride}, {closed}
    mov eax, {restart}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
.endif
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    mov eax, dword ptr [rsp - 4]
    jmp .Luser_exit
.Lsecond_task:
    mov r12, rdx
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
.if {service_restart}
    cmp r12, 2
    je .Lrestarted_service
.endif
    IPC {receive}, {send_handle}, {denied}
    IPC {send}, {receive_handle}, {denied}, 9
    IPC {receive}, {receive_handle}, {ok}
.if {service_fault} || {service_restart}
    ud2
.else
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
    jmp .Lservice_exit
.endif
.if {service_restart}
.Lrestarted_service:
    IPC {receive}, {receive_handle}, {denied}
    IPC {receive}, {receive_handle} + {generation_stride}, {ok}
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle} + {generation_stride}, {ok}
.endif
.Lservice_exit:
    mov dword ptr [rsp - 4], 0x4e4f5642
    mov eax, dword ptr [rsp - 4]
.endif
.Luser_exit:
    int 0x80
.Luser_failure:
    ud2
