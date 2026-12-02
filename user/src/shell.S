.section .text.entry,"ax"
.global _start
.set LINE_LIMIT, 64

_start:
    lea r15, [rip + .Lline]
    mov r14d, 1
    lea rbx, [rip + .Lbanner]
    call .Lprint
.Lprompt:
    lea rbx, [rip + .Lprompt_text]
    call .Lprint
    xor r12d, r12d
    xor r13d, r13d
.Lread_line:
    mov eax, {read_console}
    int {control}
    cmp eax, {console_error}
    je .Lreject
    test eax, eax
    jnz .Lfatal
    test r14b, r14b
    jz .Lnext_byte
    xor r14d, r14d
    cmp dl, 10
    je .Lread_line
.Lnext_byte:
    cmp dl, 13
    je .Lline_end
    cmp dl, 10
    je .Lline_end
    test r13d, r13d
    jnz .Lread_line
    cmp dl, 8
    je .Lbackspace
    cmp dl, 127
    je .Lbackspace
    cmp dl, ' '
    jb .Lreject
    cmp dl, '~'
    ja .Lreject
    cmp r12d, LINE_LIMIT
    jae .Lreject
    mov byte ptr [r15 + r12], dl
    inc r12d
    movzx edi, dl
    call .Lwrite_byte
    jmp .Lread_line
.Lbackspace:
    test r12d, r12d
    jz .Lread_line
    dec r12d
    lea rbx, [rip + .Lerase]
    call .Lprint
    jmp .Lread_line
.Lreject:
    mov r13d, 1
    jmp .Lread_line
.Lline_end:
    cmp dl, 13
    sete r14b
    call .Lnewline
    test r13d, r13d
    jnz .Linvalid_line
    mov rsi, r15
    lea r11, [r15 + r12]
.Ltrim_left:
    cmp rsi, r11
    je .Lprompt
    cmp byte ptr [rsi], ' '
    jne .Ltrim_right
    inc rsi
    jmp .Ltrim_left
.Ltrim_right:
    cmp byte ptr [r11 - 1], ' '
    jne .Ldispatch
    dec r11
    jmp .Ltrim_right
.Ldispatch:
    mov byte ptr [r11], 0
    lea rdi, [rip + .Lhelp]
    call .Lsame
    je .Lshow_help
    lea rdi, [rip + .Lls]
    call .Lsame
    je .Llist
    lea rdi, [rip + .Lexit]
    call .Lsame
    je .Lleave
    lea rdi, [rip + .Lload_command]
    call .Lsame
    je .Lload
    lea rdi, [rip + .Lsave_command]
    call .Lsame
    je .Lsave_usage
    lea rdi, [rip + .Lrun]
    call .Lsame
    je .Lusage
    lea rax, [rsi + 4]
    cmp rax, r11
    ja .Lunknown
    cmp dword ptr [rsi], 0x206e7572 // "run " in little-endian byte order.
    jne .Lcheck_save
    mov r11, rax
.Lskip_run_spaces:
    cmp byte ptr [r11], ' '
    jne .Lfind
    inc r11
    jmp .Lskip_run_spaces
.Lcheck_save:
    lea rax, [rsi + 5]
    cmp rax, r11
    ja .Lunknown
    cmp dword ptr [rsi], 0x65766173 // "save" in little-endian byte order.
    jne .Lunknown
    cmp byte ptr [rsi + 4], ' '
    jne .Lunknown
    mov r10, rax
.Lskip_save_spaces:
    cmp byte ptr [r10], ' '
    jne .Lsave
    inc r10
    jmp .Lskip_save_spaces

.Llist:
    mov r8d, 1
.Llist_next:
    call .Lread_name
    test eax, eax
    jnz .Lprompt
    lea rbx, [rip + .Lname]
    call .Lprint
    call .Lnewline
    inc r8d
    cmp r8d, {file_limit}
    jb .Llist_next
    jmp .Lprompt
.Lfind:
    mov r8d, 1
.Lsearch_next:
    call .Lread_name
    test eax, eax
    jnz .Lnot_found
    mov rsi, r11
    lea rdi, [rip + .Lname]
    call .Lsame
    je .Lexecute
    inc r8d
    cmp r8d, {file_limit}
    jb .Lsearch_next
    jmp .Lnot_found
.Lexecute:
    mov eax, {spawn}
    mov rdi, r8
    xor esi, esi
    int {control}
    cmp eax, {invalid_executable}
    je .Linvalid_elf
    test eax, eax
    jnz .Lstart_failed
    mov rdi, rdx
    mov eax, {wait}
    int {control}
    test eax, eax
    jnz .Lfatal
    cmp rdx, {exited}
    je .Lchild_exited
    cmp rdx, {failed}
    je .Lchild_failed
    cmp rdx, {faulted}
    je .Lchild_faulted
    jmp .Lfatal

.Lsave:
    mov r8, r11
    sub r8, r10
    mov rsi, r8
    mov edi, {storage_begin}
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    xor r9d, r9d
.Lappend_byte:
    movzx esi, byte ptr [r10 + r9]
    mov edi, {storage_append}
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    inc r9d
    cmp r9, r8
    jb .Lappend_byte
    mov edi, {storage_commit}
    xor esi, esi
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    lea rbx, [rip + .Lsaved_text]
    jmp .Lmessage
.Lload:
    mov edi, {storage_load}
    xor esi, esi
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    mov r8, rdx
    xor r9d, r9d
.Lload_byte:
    mov edi, {storage_byte}
    mov rsi, r9
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    movzx edi, dl
    call .Lwrite_byte
    inc r9d
    cmp r9, r8
    jb .Lload_byte
    call .Lnewline
    jmp .Lprompt
.Ldisk_control:
    mov eax, {storage}
    int {control}
    ret
.Lstorage_failure:
    lea rbx, [rip + .Ldisk_unavailable_text]
    cmp eax, {disk_unavailable}
    je .Lmessage
    lea rbx, [rip + .Ldisk_empty_text]
    cmp eax, {disk_empty}
    je .Lmessage
    lea rbx, [rip + .Ldisk_invalid_text]
    cmp eax, {disk_invalid}
    je .Lmessage
    lea rbx, [rip + .Ldisk_failure_text]
    jmp .Lmessage

// Read catalog entry R8 into the name buffer. Return the gate status in EAX.
.Lread_name:
    xor r9d, r9d
    lea r10, [rip + .Lname]
.Lname_byte:
    mov eax, {file_name}
    mov rdi, r8
    mov rsi, r9
    int {control}
    test eax, eax
    jnz .Lreturn
    mov byte ptr [r10 + r9], dl
    test dl, dl
    jz .Lreturn
    inc r9d
    cmp r9d, {name_limit}
    jb .Lname_byte
    mov byte ptr [r10 + r9], 0
.Lreturn:
    ret

// Compare two terminated strings at RSI and RDI, returning equality in ZF.
.Lsame:
    xor eax, eax
.Lcompare_byte:
    mov cl, byte ptr [rsi + rax]
    cmp cl, byte ptr [rdi + rax]
    jne .Lreturn
    inc eax
    test cl, cl
    jnz .Lcompare_byte
    ret

.Lshow_help:
    lea rbx, [rip + .Lhelp_text]
    jmp .Lmessage
.Lusage:
    lea rbx, [rip + .Lusage_text]
    jmp .Lmessage
.Lsave_usage:
    lea rbx, [rip + .Lsave_usage_text]
    jmp .Lmessage
.Lunknown:
    lea rbx, [rip + .Lunknown_text]
    jmp .Lmessage
.Linvalid_line:
    lea rbx, [rip + .Linvalid_text]
    jmp .Lmessage
.Lnot_found:
    lea rbx, [rip + .Lnot_found_text]
    jmp .Lmessage
.Linvalid_elf:
    lea rbx, [rip + .Linvalid_elf_text]
    jmp .Lmessage
.Lstart_failed:
    lea rbx, [rip + .Lstart_failed_text]
    jmp .Lmessage
.Lchild_exited:
    lea rbx, [rip + .Lchild_exited_text]
    jmp .Lmessage
.Lchild_failed:
    lea rbx, [rip + .Lchild_failed_text]
    jmp .Lmessage
.Lchild_faulted:
    lea rbx, [rip + .Lchild_faulted_text]
.Lmessage:
    call .Lprint
    jmp .Lprompt
.Lleave:
    xor eax, eax
    int {exit}
.Lfatal:
    ud2

.Lprint:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz .Lreturn
    call .Lwrite_byte
    inc rbx
    jmp .Lprint
.Lnewline:
    mov edi, 10
.Lwrite_byte:
    int {console}
    test eax, eax
    jnz .Lfatal
    ret

.Lhelp: .asciz "help"
.Lls: .asciz "ls"
.Lexit: .asciz "exit"
.Lrun: .asciz "run"
.Lsave_command: .asciz "save"
.Lload_command: .asciz "load"
.Lbanner: .asciz "NovaOS user shell. Type help for commands.\n"
.Lprompt_text: .asciz "nova$ "
.Lhelp_text: .asciz "ls          List executables\nrun <name>  Run an ELF file\nsave <text> Save a note to the data disk\nload        Display the saved note\nexit        Return to the boot console\n"
.Lusage_text: .asciz "Usage: run <name>\n"
.Lsave_usage_text: .asciz "Usage: save <text>\n"
.Lsaved_text: .asciz "Saved.\n"
.Ldisk_unavailable_text: .asciz "Data disk unavailable.\n"
.Ldisk_empty_text: .asciz "No saved note.\n"
.Ldisk_invalid_text: .asciz "Invalid data disk or record.\n"
.Ldisk_failure_text: .asciz "Storage request failed.\n"
.Lunknown_text: .asciz "Unknown command. Type help for commands.\n"
.Linvalid_text: .asciz "Invalid or too long command.\n"
.Lnot_found_text: .asciz "File not found.\n"
.Linvalid_elf_text: .asciz "Invalid executable.\n"
.Lstart_failed_text: .asciz "Could not start program.\n"
.Lchild_exited_text: .asciz "Program exited.\n"
.Lchild_failed_text: .asciz "Program returned an error.\n"
.Lchild_faulted_text: .asciz "Program faulted.\n"
.Lerase: .byte 8, ' ', 8, 0

.section .data.user,"aw"
    .byte 0
.section .bss.user,"aw",@nobits
.Lline: .zero LINE_LIMIT + 1
.Lname: .zero {name_limit} + 1
