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

.macro IPC_CHILD operation, base, offset, status
    lea rdi, [\base + \offset]
    mov eax, \operation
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

.macro START_BACKGROUND
    mov eax, {start_async}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
.endm

.macro TASK_CONTROL operation, argument, status
    mov eax, \operation
    mov rdi, \argument
    int {task_control}
    cmp rax, \status
    jne .Luser_failure
.endm

// These probes use explicit instructions because the Rust target uses soft float.
.macro CHECK_INITIAL_FP
    sub rsp, 512
    fxsave64 [rsp]
    cmp dword ptr [rsp], 0x037f
    jne .Luser_failure
    cmp byte ptr [rsp + 4], 0
    jne .Luser_failure
    cmp dword ptr [rsp + 24], 0x1f80
    jne .Luser_failure
    // Check the x87/MMX payload and all sixteen XMM registers.
    mov ecx, 32
.Linitial_fp\@:
    cmp qword ptr [rsp + rcx], 0
    jne .Luser_failure
    add ecx, 8
    cmp ecx, 416
    jb .Linitial_fp\@
    add rsp, 512
.endm

.macro SET_FP marker
    mov eax, \marker
    movd xmm0, eax
    pshufd xmm0, xmm0, 0
    not eax
    movd xmm15, eax
    pshufd xmm15, xmm15, 0
    sub rsp, 8
    mov dword ptr [rsp], \marker
    fild dword ptr [rsp]
    mov dword ptr [rsp], 0x1f80 | ((\marker & 3) << 13)
    ldmxcsr [rsp]
    mov word ptr [rsp], 0x037f | ((\marker & 3) << 10)
    fldcw [rsp]
    add rsp, 8
.endm

.macro CHECK_FP marker
    mov eax, \marker
    movd xmm1, eax
    pshufd xmm1, xmm1, 0
    pcmpeqd xmm1, xmm0
    pmovmskb ecx, xmm1
    cmp ecx, 0xffff
    jne .Luser_failure
    not eax
    movd xmm1, eax
    pshufd xmm1, xmm1, 0
    pcmpeqd xmm1, xmm15
    pmovmskb ecx, xmm1
    cmp ecx, 0xffff
    jne .Luser_failure
    sub rsp, 8
    stmxcsr [rsp]
    cmp dword ptr [rsp], 0x1f80 | ((\marker & 3) << 13)
    jne .Luser_failure
    fnstcw [rsp]
    cmp word ptr [rsp], 0x037f | ((\marker & 3) << 10)
    jne .Luser_failure
    fistp dword ptr [rsp]
    cmp dword ptr [rsp], \marker
    jne .Luser_failure
    add rsp, 8
.endm

.macro WAIT_CONTEXT handle, status, marker
.if {wait_peer} || {wait_fault}
    SET_FP \marker
.endif
    mov r11d, \marker
    push r11
    std
    IPC {receive_wait}, \handle, \status
    pushfq
    pop rcx
    cld
    test ecx, 0x400
    jz .Luser_failure
    pop rcx
    cmp rcx, r11
    jne .Luser_failure
    cmp r11d, \marker
    jne .Luser_failure
.if {wait_peer} || {wait_fault}
    CHECK_FP \marker
.endif
.endm

.fill 16, 1, 0xcc
.global _start
_start:
    cmp rcx, {ap_probe_mode}
    je .Lap_probe
    cmp rcx, {queue_mode}
    je .Lqueue_task
    cmp rcx, {calls_mode}
    je .Lcalls_task
    cmp rcx, {ipc_mode}
    je .Lipc_task
    cmp dword ptr [rip + .Linitial_word], 0x13572468
    jne .Luser_failure
    cmp byte ptr [rip + .Ltask_byte], 0
    jne .Luser_failure
    mov byte ptr [rip + .Ltask_byte], dil
.if {fpu} || {scheduler} || {wait_peer} || {wait_fault}
    CHECK_INITIAL_FP
.endif
.if {kernel_read}
    movabs rax, 0xffffffff80000000
    mov al, byte ptr [rax]
.elseif {text_write}
    mov byte ptr [rip + _start], 0x90
    ud2
.elseif {data_execute}
    call .Lreturn_byte
    ud2
.elseif {scheduler}
    cmp edi, 1
    jne .Lscheduler_service
    SET_FP 0x13572468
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
    CHECK_FP 0x13572468
    cmp byte ptr [rip + .Ltask_byte], 1
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {ok}
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {closed}
    mov eax, 0x4e4f5641
    jmp .Luser_exit
.Lscheduler_service:
    SET_FP 0x24681357
    mov eax, {start_async}
    int {run_service}
    cmp rax, {denied}
    jne .Luser_failure
    IPC {receive}, {receive_handle}, {ok}
    mov r13, rdx
    SPIN 850000, 0x24681357
    CHECK_FP 0x24681357
    cmp byte ptr [rip + .Ltask_byte], 2
    jne .Luser_failure
    lea rsi, [r13 + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
    mov eax, 0x4e4f5642
    jmp .Luser_exit
.elseif {multi_service}
    cmp rcx, {health_mode}
    je .Lhealth_service
    cmp rcx, {worker_mode}
    je .Lworker_service
    cmp edi, 1
    je .Lclient_a
    cmp edi, 2
    je .Lservice_a
    cmp edi, 3
    je .Lclient_b
    cmp edi, 4
    je .Lservice_b
    jmp .Luser_failure
.Lclient_a:
    cmp rcx, {increment_mode}
    je .Lincrement
    cmp rcx, {launcher_mode}
    je .Llauncher
    cmp rcx, {init_mode}
    je .Linit
    mov edi, 'X'
    int {console_write}
    cmp eax, {denied}
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle} + {service_stride}, {denied}
    IPC {send}, {send_handle}, {ok}, {request}
    START_BACKGROUND
.if {multi_fault}
    WAIT_CONTEXT {reply_receive_handle}, {closed}, 0x13572468
    mov eax, {restart}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp rdx, 2
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle}, {denied}
    IPC {send}, {send_handle} + {generation_stride}, {ok}, {retry_request}
    START_BACKGROUND
    WAIT_CONTEXT {reply_receive_handle} + {generation_stride}, {ok}, 0x13572468
    cmp rdx, {retry_reply}
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle} + {generation_stride}, {closed}
.else
    WAIT_CONTEXT {reply_receive_handle}, {ok}, 0x13572468
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle}, {closed}
.endif
    cmp byte ptr [rip + .Ltask_byte], 1
    jne .Luser_failure
    mov eax, 0x4e4f5641
    jmp .Luser_exit
.Lincrement:
    mov r13, rsi
    IPC {receive_wait}, {reply_receive_handle} + {service_stride}, {denied}
    mov rsi, r13
    IPC_REGISTER {send}, {send_handle}, {ok}
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    IPC {receive}, {reply_receive_handle}, {ok}
    mov r13, rdx
    IPC {receive}, {reply_receive_handle}, {closed}

    lea rbx, [rip + .Lresult_prefix]
    mov r14d, 0x4e4f5641
.Lprint_result:
    call .Lwrite_string
    // Store digits least significant first, then pop them up to the LF.
    mov rax, r13
    mov ecx, 10
    push 10
.Lresult_digit:
    xor edx, edx
    div rcx
    add edx, '0'
    push rdx
    test rax, rax
    jnz .Lresult_digit
.Lprint_digit:
    pop rdi
    int {console_write}
    test eax, eax
    jne .Luser_failure
    cmp edi, 10
    jne .Lprint_digit
    mov eax, r14d
    jmp .Luser_exit
.Lwrite_string:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz .Lstring_done
    int {console_write}
    test eax, eax
    jne .Luser_failure
    inc rbx
    jmp .Lwrite_string
.Lstring_done:
    ret
.Lresult_prefix: .asciz "Result: "
.Lworker_prefix: .asciz "Worker result: "
.Lhealth_online: .asciz "Health service online.\n"
.equ LINE_BYTES, . - .Lhealth_online - 1
.if LINE_BYTES > 32
.error "Console line exceeds stack buffer"
.endif
.Lhealth_service:
    mov r15, rsi
    TASK_CONTROL {task_spawn}, {worker_executable}, {task_denied}
    // Write a whole line before the parent can preempt and log.
    sub rsp, 32
    lea rsi, [rip + .Lhealth_online]
    mov rdi, rsp
    mov ecx, OFFSET LINE_BYTES
    cld
    rep movsb
    mov rsi, OFFSET LINE_BYTES
    mov rdi, rsp
    mov eax, {task_console_write}
    int {task_control}
    add rsp, 32
    cmp rax, {task_ok}
    je .Lhealth_yield
    // Kernels without serial-console only provide the byte gate.
    cmp rax, {task_invalid_operation}
    jne .Luser_failure
    lea rbx, [rip + .Lhealth_online]
    call .Lwrite_string
.Lhealth_yield:
    IPC_CHILD {receive}, r15, 0, {denied}
    TASK_CONTROL {task_yield}, 0, {task_ok}
    jmp .Lhealth_yield
.Lworker_service:
    mov r15, rdx
    IPC_CHILD {receive}, r15, {child_request_send}, {denied}
    IPC_CHILD {receive}, r15, {child_request_receive}, {ok}
    mov r13, rdx
    add r13, 1
    // Leave a reply pending on the overflow path so retirement exercises discard.
    setc r14b
    mov rsi, r13
    IPC_CHILD {send}, r15, {child_reply_send}, {ok}
    test r14b, r14b
    jnz .Luser_failure
    mov eax, {supervised_exit_marker}
    jmp .Luser_exit
.Linit:
    TASK_CONTROL {task_spawn}, {hello_executable}, {task_not_found}
    movabs rsi, {first_worker_receive}
    TASK_CONTROL {task_spawn}, {health_executable}, {task_ok}
    mov r12, rdx
    TASK_CONTROL {task_grant_ipc}, r12, {task_denied}
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Luser_failure

    // A request outside the worker's range exercises the supervisor's restart policy.
    xor esi, esi
    TASK_CONTROL {task_spawn}, {worker_executable}, {task_ok}
    mov r13, rdx
    TASK_CONTROL {task_spawn}, {worker_executable}, {task_busy}
    TASK_CONTROL {task_wait}, r13, {task_busy}
    TASK_CONTROL {task_grant_ipc}, r13, {task_ok}
    mov r15, rdx
    TASK_CONTROL {task_grant_ipc}, r13, {task_busy}
    IPC_CHILD {receive}, r15, {child_request_receive}, {denied}
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Luser_failure
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Luser_failure
    mov rsi, -1
    IPC_CHILD {send}, r15, {child_request_send}, {ok}
    TASK_CONTROL {task_wait}, r13, {task_ok}
    cmp rdx, {task_faulted}
    jne .Luser_failure
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Luser_failure

    xor esi, esi
    TASK_CONTROL {task_spawn}, {worker_executable}, {task_ok}
    cmp rdx, r13
    jbe .Luser_failure
    mov r14, rdx
    TASK_CONTROL {task_grant_ipc}, r14, {task_ok}
    mov rbx, rdx
    cmp rbx, r15
    je .Luser_failure
    TASK_CONTROL {task_wait}, r13, {task_not_found}
    mov esi, 99
    IPC_CHILD {send}, r15, {child_request_send}, {denied}
    IPC_CHILD {receive}, r15, {child_reply_receive}, {denied}
    IPC_CHILD {receive}, rbx, {child_reply_receive}, {empty}
    IPC_CHILD {send}, rbx, {child_reply_receive}, {denied}
    mov esi, 41
    IPC_CHILD {send}, rbx, {child_request_send}, {ok}
    TASK_CONTROL {task_wait}, r14, {task_ok}
    cmp rdx, {task_exited}
    jne .Luser_failure
    IPC_CHILD {receive}, rbx, {child_reply_receive}, {ok}
    cmp rdx, 42
    jne .Luser_failure
    mov r13, rdx
    IPC_CHILD {receive}, rbx, {child_reply_receive}, {denied}
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Luser_failure
    lea rbx, [rip + .Lworker_prefix]
    mov r14d, 0x4e4f5641
    jmp .Lprint_result
.Llauncher:
    TASK_CONTROL 255, 0, {task_invalid_operation}
    TASK_CONTROL {task_spawn}, 0, {task_not_found}
    TASK_CONTROL {task_wait}, 2, {task_not_found}
    mov r12d, 2
.Llaunch_child:
    TASK_CONTROL {task_spawn}, {hello_executable}, {task_ok}
    cmp rdx, r12
    jne .Luser_failure
    TASK_CONTROL {task_spawn}, {hello_executable}, {task_busy}
    lea r13, [r12 - 1]
    TASK_CONTROL {task_wait}, r13, {task_not_found}
    TASK_CONTROL {task_wait}, r12, {task_ok}
    cmp rdx, {child_outcome}
    jne .Luser_failure
    TASK_CONTROL {task_wait}, r12, {task_not_found}
    inc r12d
    cmp r12d, 4
    jb .Llaunch_child
    mov eax, 0x4e4f5641
    jmp .Luser_exit
.Lservice_a:
.if {multi_fault}
    cmp rdx, 2
    je .Lservice_a_restarted
.endif
    WAIT_CONTEXT {receive_handle}, {ok}, 0x24681357
.if {multi_fault}
    SPIN 400000, 0x24681357
    ud2
.Lservice_a_restarted:
    IPC {receive_wait}, {receive_handle}, {denied}
    WAIT_CONTEXT {receive_handle} + {generation_stride}, {ok}, 0x24681357
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle} + {generation_stride}, {ok}
.else
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
.endif
    cmp byte ptr [rip + .Ltask_byte], 2
    jne .Luser_failure
    mov eax, 0x4e4f5642
    jmp .Luser_exit
.Lclient_b:
    IPC {send}, {send_handle}, {denied}, 7
    IPC {send}, {send_handle} + {service_stride}, {ok}, 59
    START_BACKGROUND
    WAIT_CONTEXT {reply_receive_handle} + {service_stride}, {ok}, 0x35792468
    cmp rdx, 118
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle} + {service_stride}, {closed}
    cmp byte ptr [rip + .Ltask_byte], 3
    jne .Luser_failure
    mov eax, 0x4e4f5643
    jmp .Luser_exit
.Lservice_b:
    cmp rdx, 1
    jne .Luser_failure
    IPC {receive_wait}, {receive_handle}, {denied}
    WAIT_CONTEXT {receive_handle} + {service_stride}, {ok}, 0x46813579
    mov r13, rdx
.if {multi_fault}
    SPIN 2000000, 0x46813579
.endif
    cmp byte ptr [rip + .Ltask_byte], 4
    jne .Luser_failure
    lea rsi, [r13 + r13]
    IPC_REGISTER {send}, {reply_send_handle} + {service_stride}, {ok}
    mov eax, 0x4e4f5644
    jmp .Luser_exit
.elseif !{sync} && !{service_fault} && !{service_restart}
    cmp edi, 1
    jne .Lwait_service
.if {wait_peer} || {wait_fault}
    IPC {receive_wait}, {send_handle}, {denied}
    IPC {receive_wait}, {reply_receive_handle}, {would_block}
.endif
.if {wait_peer}
    START_BACKGROUND
    // Give the service a timer slice to block on the empty request mailbox.
    SPIN 220000, 0x13572468
    IPC {receive_wait}, {reply_receive_handle}, {would_block}
.endif
.if !{wait_cancel}
    IPC {send}, {send_handle}, {ok}, {request}
.if !{wait_peer}
    START_BACKGROUND
.endif
.if {wait_fault}
    WAIT_CONTEXT {reply_receive_handle}, {closed}, 0x13572468
    test rdx, rdx
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle}, {closed}
    IPC {send}, {send_handle}, {closed}, 7
    mov eax, {restart}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp rdx, 2
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle}, {denied}
    IPC {send}, {send_handle}, {denied}, 7
    IPC {receive_wait}, {reply_receive_handle} + {generation_stride}, {would_block}
    IPC {send}, {send_handle} + {generation_stride}, {ok}, {retry_request}
    START_BACKGROUND
    WAIT_CONTEXT {reply_receive_handle} + {generation_stride}, {ok}, 0x13572468
    cmp rdx, {retry_reply}
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle} + {generation_stride}, {closed}
.else
    WAIT_CONTEXT {reply_receive_handle}, {ok}, 0x13572468
    cmp rdx, {expected_reply}
    jne .Luser_failure
    IPC {receive_wait}, {reply_receive_handle}, {closed}
.endif
.endif
    cmp byte ptr [rip + .Ltask_byte], 1
    jne .Luser_failure
    mov eax, 0x4e4f5641
    jmp .Luser_exit
.Lwait_service:
.if {wait_fault}
    cmp rdx, 2
    je .Lwait_replacement
.endif
    WAIT_CONTEXT {receive_handle}, {ok}, 0x24681357
.if {wait_fault}
    ud2
.Lwait_replacement:
    IPC {receive_wait}, {receive_handle}, {denied}
    WAIT_CONTEXT {receive_handle} + {generation_stride}, {ok}, 0x24681357
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle} + {generation_stride}, {ok}
.else
    lea rsi, [rdx + 1]
    IPC_REGISTER {send}, {reply_send_handle}, {ok}
.endif
    cmp byte ptr [rip + .Ltask_byte], 2
    jne .Luser_failure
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
.if {fpu}
    SET_FP 0x13572468
.endif
    mov eax, {dispatch}
    int {run_service}
    cmp rax, {ok}
    jne .Luser_failure
    cmp r11d, 0x13572468
    jne .Luser_failure
.if {fpu}
    CHECK_FP 0x13572468
.endif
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
.if {fpu}
    SET_FP 0x24681357
.endif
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
.if {fpu}
    CHECK_FP 0x24681357
.endif
    mov dword ptr [rsp - 4], 0x4e4f5642
    mov eax, dword ptr [rsp - 4]
.endif
.Luser_exit:
    int {user_exit}
.Luser_failure:
    ud2

// The kernel runs this disposable task on application processors, one slice
// per entry to ring zero. Each slice checks what the previous one left.
.macro AP_PROBE_CHECK
    movabs rax, {ap_probe_marker}
    cmp rbx, rax
    jne .Luser_failure
    lea rcx, [rax + 1]
    cmp rbp, rcx
    jne .Luser_failure
    lea rcx, [rax + 2]
    cmp r12, rcx
    jne .Luser_failure
    lea rcx, [rax + 3]
    cmp r13, rcx
    jne .Luser_failure
    lea rcx, [rax + 4]
    cmp r14, rcx
    jne .Luser_failure
    lea rcx, [rax + 5]
    cmp r15, rcx
    jne .Luser_failure
    movq rcx, xmm0
    cmp rcx, rax
    jne .Luser_failure
    movq rcx, xmm15
    cmp rcx, r15
    jne .Luser_failure
.endm

.Lap_probe:
    CHECK_INITIAL_FP
    movabs rbx, {ap_probe_marker}
    lea rbp, [rbx + 1]
    lea r12, [rbx + 2]
    lea r13, [rbx + 3]
    lea r14, [rbx + 4]
    lea r15, [rbx + 5]
    movq xmm0, rbx
    movq xmm15, r15
    xor r10d, r10d
    xor r11d, r11d
    mov rax, rbx
    int {task_control}
    cmp rax, {ap_probe_reply}
    jne .Luser_failure
    AP_PROBE_CHECK
    // Load a data selector into GS, which zeroes this CPU's GS base. The
    // kernel must not rely on it after the timer interrupts this loop.
    mov ax, ss
    mov gs, ax
.Lap_probe_spin:
    inc r10
    test r11, r11
    jz .Lap_probe_spin
    AP_PROBE_CHECK
    movabs rax, {ap_probe_done}
    int {user_exit}
    movabs rax, {ap_probe_fault}
    mov al, byte ptr [rax]
    jmp .Luser_failure

// A run-queue task spins until the kernel sets R11 on its last slice, then
// checks its per-task markers and exits with the marker in RAX.
.Lqueue_task:
    CHECK_INITIAL_FP
    movabs rbx, {queue_marker}
    xor rbx, rdi
    movq xmm1, rbx
    xor r10d, r10d
    xor r11d, r11d
.Lqueue_spin:
    inc r10
    test r11, r11
    jz .Lqueue_spin
    movabs rax, {queue_marker}
    xor rax, rdi
    cmp rbx, rax
    jne .Luser_failure
    movq rcx, xmm1
    cmp rcx, rax
    jne .Luser_failure
    int {user_exit}
    jmp .Luser_failure

// Write the byte in EDI to the console and fail unless the kernel returns
// the status. RAX holds the marker beforehand, so an unanswered call fails.
.macro CALLS_WRITE status
    mov rax, rbx
    int {console_write}
    cmp rax, \status
    jne .Luser_failure
.endm

// A system-call task runs on application processors. It yields, writes a
// line byte by byte, writes an invalid byte and asks to spawn a program,
// checking each status. RBX and XMM1 hold its marker across every call.
.Lcalls_task:
    CHECK_INITIAL_FP
    mov r12, rdi
    movabs rbx, {calls_marker}
    xor rbx, r12
    movq xmm1, rbx
    mov r13d, {calls_yields}
.Lcalls_yield:
    mov eax, {task_yield}
    int {task_control}
    cmp rax, {task_ok}
    jne .Luser_failure
    dec r13d
    jnz .Lcalls_yield
    movabs r14, {calls_text}
.Lcalls_text:
    movzx edi, r14b
    CALLS_WRITE {console_ok}
    shr r14, 8
    jnz .Lcalls_text
    lea edi, [r12 + 0x30]
    CALLS_WRITE {console_ok}
    mov edi, 0x0a
    CALLS_WRITE {console_ok}
    mov edi, 0x07
    CALLS_WRITE {console_invalid}
    mov eax, {task_spawn}
    mov edi, {hello_executable}
    int {task_control}
    cmp rax, {task_denied}
    jne .Luser_failure
    movabs rax, {calls_marker}
    xor rax, r12
    cmp rbx, rax
    jne .Luser_failure
    movq rcx, xmm1
    cmp rcx, rax
    jne .Luser_failure
    int {user_exit}
    jmp .Luser_failure

// An IPC task runs on application processors. RDI holds its identifier.
// An odd identifier is a client: it sends 1 to the rounds count and waits
// for each value back incremented. An even one echoes every value it
// receives plus one until a receive reports that the client exited, and
// fails unless it echoed every round. Both exit with the marker XOR their
// identifier in RAX.
.Lipc_task:
    CHECK_INITIAL_FP
    mov r12, rdi
    xor r13d, r13d
    test r12d, 1
    jz .Lipc_echo
.Lipc_client:
    inc r13
    cmp r13, {ipc_rounds}
    ja .Lipc_done
    mov eax, {send}
    mov edi, {send_handle}
    mov rsi, r13
    int {user_ipc}
    cmp rax, {ok}
    jne .Luser_failure
    mov eax, {receive_wait}
    mov edi, {reply_receive_handle}
    int {user_ipc}
    cmp rax, {ok}
    jne .Luser_failure
    lea rcx, [r13 + 1]
    cmp rdx, rcx
    jne .Luser_failure
    jmp .Lipc_client
.Lipc_echo:
    mov eax, {receive_wait}
    mov edi, {receive_handle}
    int {user_ipc}
    cmp rax, {closed}
    je .Lipc_echo_closed
    cmp rax, {ok}
    jne .Luser_failure
    inc r13
    cmp rdx, r13
    jne .Luser_failure
    mov eax, {send}
    mov edi, {reply_send_handle}
    lea rsi, [rdx + 1]
    int {user_ipc}
    cmp rax, {ok}
    jne .Luser_failure
    jmp .Lipc_echo
.Lipc_echo_closed:
    cmp r13, {ipc_rounds}
    jne .Luser_failure
.Lipc_done:
    movabs rax, {ipc_marker}
    xor rax, r12
    int {user_exit}
    jmp .Luser_failure

.section .data.user,"aw"
.Linitial_word: .long 0x13572468
.Lreturn_byte: .byte 0xc3

.section .bss.user,"aw",@nobits
.Ltask_byte: .zero 1
