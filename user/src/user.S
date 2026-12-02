.section .text.entry,"ax"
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

.macro SPIN iterations, marker
    mov ecx, \iterations
    xor r10d, r10d
    mov r11d, \marker
    mov r12d, \marker
    push \marker
    std
.Lspin\@:
    inc r10d
    dec ecx
    jne .Lspin\@
    pushfq
    pop rax
    cld
    test eax, 0x400
    jz .Luser_failure
    pop rax
    cmp eax, \marker
    jne .Luser_failure
    cmp r10d, \iterations
    jne .Luser_failure
    cmp r11d, \marker
    jne .Luser_failure
    cmp r12d, \marker
    jne .Luser_failure
.endm

.fill 16, 1, 0xcc
.global _start
_start:
    cmp dword ptr [rip + .Linitial_word], 0x13572468
    jne .Luser_failure
    cmp byte ptr [rip + .Ltask_byte], 0
    jne .Luser_failure
    mov byte ptr [rip + .Ltask_byte], dil
.if {kernel_read}
    movabs rax, 0xffffffff80000000
    mov al, byte ptr [rax]
.elseif {text_write}
    mov byte ptr [rip + _start], 0x90
    ud2
.elseif {data_execute}
    call .Lreturn_byte
    ud2
.elseif {fpu}
    fninit
    ud2
.elseif {scheduler}
    cmp edi, 1
    jne .Lscheduler_service
    IPC {send}, {send_handle}, {ok}, {request}
    mov eax, {start_async}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    mov eax, {start_async}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    SPIN 2000000, 0x13572468
    cmp byte ptr [rip + .Ltask_byte], 1
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {ok}
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {closed}
    mov eax, 0x4e4f5641
    jmp .Luser_exit
.Lscheduler_service:
    mov eax, {start_async}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    IPC {receive}, {receive_handle}, {ok}
    mov r13, rdx
    SPIN 850000, 0x24681357
    cmp byte ptr [rip + .Ltask_byte], 2
    jne .Luser_failure
    lea rsi, [r13 + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
    mov eax, 0x4e4f5642
    jmp .Luser_exit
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
    cmp byte ptr [rip + .Ltask_byte], 1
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
    cmp byte ptr [rip + .Ltask_byte], 1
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
    int {user_exit}
.Luser_failure:
    ud2

.section .data.user,"aw"
.Linitial_word: .long 0x13572468
.Lreturn_byte: .byte 0xc3

.section .bss.user,"aw",@nobits
.Ltask_byte: .zero 1
