.section .text.entry,"ax"
.macro TASK_CONTROL operation, argument, status
    mov eax, \operation
    mov rdi, \argument
    int {task_control}
    cmp rax, \status
    jne .Lfailure
.endm

.macro BUFFER_CALL operation, first, second, third, status
    mov eax, \operation
    mov rdi, \first
    mov rsi, \second
    mov rdx, \third
    int {task_control}
    cmp rax, \status
    jne .Lfailure
.endm

.fill 32, 1, 0xcc
.global _start
_start:
    cmp rcx, {buffers_mode}
    je .Lbuffers
    cmp rcx, {buffer_worker_mode}
    je .Lbuffer_worker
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

    // Write a whole line before the parent can preempt and log.
    sub rsp, 32
    lea rsi, [rip + .Lmessage]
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
    je .Ldone
    // Kernels without serial-console only provide the byte gate.
    cmp rax, {task_invalid_operation}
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

// The shared-buffer supervisor grants one buffer to successive workers.
// Word 0 holds the marker, word 1 the worker's answer, word 2 the go flag
// and word 3 the worker's start flag. A read-write worker's write reaches the
// owner. A read-only worker's write, and any access after revocation or
// destruction, faults only the worker.
.macro WAIT_STARTED
.Lstarted\@:
    cmp qword ptr [rbx + 24], 0
    jne .Lstarted_done\@
    TASK_CONTROL {task_yield}, 0, {task_ok}
    jmp .Lstarted\@
.Lstarted_done\@:
.endm

.macro SPAWN_WORKER rights
    xor esi, esi
    TASK_CONTROL {task_spawn}, {worker_executable}, {task_ok}
    mov r13, rdx
    BUFFER_CALL {buffer_grant}, r13, rbx, \rights, {task_ok}
.endm

.macro EXPECT_CHILD outcome
    TASK_CONTROL {task_wait}, r13, {task_ok}
    cmp rdx, \outcome
    jne .Lfailure
.endm

.Lbuffers:
    movabs rsi, {first_worker_receive}
    TASK_CONTROL {task_spawn}, {health_executable}, {task_ok}
    mov r12, rdx
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Lfailure
    TASK_CONTROL {buffer_create}, 0, {task_bad_argument}
    TASK_CONTROL {buffer_create}, {buffer_max_pages} + 1, {task_bad_argument}
    TASK_CONTROL {buffer_create}, 2, {task_ok}
    mov rbx, rdx
    movabs rax, {buffer_marker}
    mov qword ptr [rbx], rax
    mov qword ptr [rbx + 4096], rax
    BUFFER_CALL {buffer_grant}, r12, rbx, {buffer_write}, {task_bad_argument}

    // The go flag is set only after the grant checks, so that a preempted
    // supervisor never checks a worker that already exited.
    mov qword ptr [rbx + 16], 0
    SPAWN_WORKER {buffer_read} | {buffer_write}
    BUFFER_CALL {buffer_grant}, r13, rbx, {buffer_read}, {task_busy}
    lea rcx, [rbx + 4096]
    BUFFER_CALL {buffer_grant}, r13, rcx, {buffer_read}, {task_not_found}
    mov qword ptr [rbx + 16], 1
    EXPECT_CHILD {task_exited}
    movabs rax, {buffer_marker} + 1
    cmp qword ptr [rbx + 8], rax
    jne .Lfailure
    cmp qword ptr [rbx + 24], 1
    jne .Lfailure
    BUFFER_CALL {buffer_grant}, r13, rbx, {buffer_read}, {task_not_found}

    mov qword ptr [rbx + 8], 0
    mov qword ptr [rbx + 24], 0
    SPAWN_WORKER {buffer_read}
    EXPECT_CHILD {task_faulted}
    cmp qword ptr [rbx + 24], 0
    jne .Lfailure

    mov qword ptr [rbx + 16], 0
    SPAWN_WORKER {buffer_read} | {buffer_write}
    WAIT_STARTED
    BUFFER_CALL {buffer_revoke}, r13, rbx, 0, {task_ok}
    BUFFER_CALL {buffer_revoke}, r13, rbx, 0, {task_not_found}
    EXPECT_CHILD {task_faulted}

    mov qword ptr [rbx + 24], 0
    SPAWN_WORKER {buffer_read} | {buffer_write}
    WAIT_STARTED
    TASK_CONTROL {buffer_destroy}, rbx, {task_ok}
    TASK_CONTROL {buffer_destroy}, rbx, {task_not_found}
    EXPECT_CHILD {task_faulted}

    // Freed frames come back scrubbed. Fill the shared window, then leave
    // one buffer for retirement to free.
    TASK_CONTROL {buffer_create}, 2, {task_ok}
    mov rbx, rdx
    cmp qword ptr [rbx], 0
    jne .Lfailure
    cmp qword ptr [rbx + 24], 0
    jne .Lfailure
    cmp qword ptr [rbx + 4096], 0
    jne .Lfailure
    TASK_CONTROL {buffer_create}, 1, {task_ok}
    mov r13, rdx
    // The kernel keeps 512 buffer records (ADR 0101), so the shared window
    // bounds this task: the largest buffers fill the rest of it but one page,
    // and one more does not fit.
    mov r15, {window_fill}
.Lfill_window:
    TASK_CONTROL {buffer_create}, {buffer_max_pages}, {task_ok}
    dec r15
    jnz .Lfill_window
    TASK_CONTROL {buffer_create}, {buffer_max_pages}, {task_no_memory}
    lea r14, [r13 + 0x1000]
    mov r15, {window_fill}
.Lempty_window:
    TASK_CONTROL {buffer_destroy}, r14, {task_ok}
    add r14, {buffer_max_pages} * 0x1000
    dec r15
    jnz .Lempty_window
    TASK_CONTROL {buffer_destroy}, r13, {task_ok}
    TASK_CONTROL {task_yield}, 0, {task_ok}
    cmp rdx, r12
    jne .Lfailure
    // Exit while a worker still uses the buffer. Retirement revokes it.
    movabs rax, {buffer_marker}
    mov qword ptr [rbx], rax
    SPAWN_WORKER {buffer_read} | {buffer_write}
    WAIT_STARTED
    mov eax, 0x4e4f5641
    int {user_exit}
    jmp .Lfailure

// A buffer worker waits for its grant, checks the marker, marks itself
// started and yields until the go flag is set. It then writes its answer and
// exits.
.Lbuffer_worker:
    TASK_CONTROL {buffer_create}, 1, {task_denied}
    TASK_CONTROL {buffer_destroy}, 0, {task_denied}
    // The timer can run a new worker before the supervisor grants it.
.Lbuffer_grant_wait:
    mov eax, {buffer_query}
    xor edi, edi
    int {task_control}
    test rax, rax
    jz .Lbuffer_granted
    cmp rax, {task_not_found}
    jne .Lfailure
    TASK_CONTROL {task_yield}, 0, {task_ok}
    jmp .Lbuffer_grant_wait
.Lbuffer_granted:
    mov r13, rdx
    mov r14, rsi
    TASK_CONTROL {buffer_query}, 1, {task_not_found}
    cmp r14, {buffer_detail}
    je .Lbuffer_writable
    cmp r14, {buffer_detail} - 0x200
    jne .Lfailure
.Lbuffer_writable:
    movabs rax, {buffer_marker}
    cmp qword ptr [r13], rax
    jne .Lfailure
    mov qword ptr [r13 + 24], 1
.Lbuffer_go:
    cmp qword ptr [r13 + 16], 0
    jne .Lbuffer_answer
    TASK_CONTROL {task_yield}, 0, {task_ok}
    jmp .Lbuffer_go
.Lbuffer_answer:
    movabs rax, {buffer_marker} + 1
    mov qword ptr [r13 + 8], rax
    mov eax, {supervised_exit_marker}
    int {user_exit}
    jmp .Lfailure

.Lmessage: .asciz "Hello from NovaOS user space!\n"
.equ LINE_BYTES, . - .Lmessage - 1
.if LINE_BYTES > 32
.error "Console line exceeds stack buffer"
.endif
.section .data.user,"aw"
.Linitialized: .byte 0x5a
.section .bss.user,"aw",@nobits
.Lzeroed: .zero 1
