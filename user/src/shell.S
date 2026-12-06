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
    mov r10, rsi
.Lfind_separator:
    cmp r10, r11
    je .Ldispatch_word
    cmp byte ptr [r10], ' '
    je .Lsplit_command
    inc r10
    jmp .Lfind_separator
.Lsplit_command:
    mov byte ptr [r10], 0
.Lskip_argument_spaces:
    inc r10
    cmp byte ptr [r10], ' '
    je .Lskip_argument_spaces
.Ldispatch_word:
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
    lea rdi, [rip + .Lfiles_command]
    call .Lsame
    je .Lfiles
    lea rdi, [rip + .Lsave_command]
    call .Lsame
    je .Lsave
    lea rdi, [rip + .Lrun]
    call .Lsame
    je .Lrun_file
    lea rdi, [rip + .Lrun_disk]
    call .Lsame
    je .Lrun_disk_file
    lea rdi, [rip + .Lpkg]
    call .Lsame
    je .Lpackage_command
    lea rdi, [rip + .Lrun_write]
    call .Lsame
    je .Lrun_file_with_write
    lea rdi, [rip + .Lrun_net]
    call .Lsame
    je .Lrun_file_with_udp
    lea rdi, [rip + .Lrun_tcp]
    call .Lsame
    je .Lrun_file_with_tcp
    lea rdi, [rip + .Lrun_repository]
    call .Lsame
    je .Lrun_file_with_repository
    lea rdi, [rip + .Lrun_desktop]
    call .Lsame
    je .Lrun_file_with_display
    lea rdi, [rip + .Lwrite_command]
    call .Lsame
    je .Lwrite_file
    lea rdi, [rip + .Lappend_command]
    call .Lsame
    je .Lappend_file
    lea rdi, [rip + .Lcat_command]
    call .Lsame
    je .Lcat_file
    lea rdi, [rip + .Lrm_command]
    call .Lsame
    je .Lremove_file
    jmp .Lunknown

.Llist:
    cmp r10, r11
    jne .Lunknown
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
.Lrun_file:
    mov ebp, {spawn_args}
    jmp .Lrun_common
.Lrun_file_with_write:
    mov ebp, {spawn_writer}
    jmp .Lrun_common
.Lrun_file_with_udp:
    mov ebp, {spawn_udp}
    jmp .Lrun_common
.Lrun_file_with_tcp:
    mov ebp, {spawn_tcp}
    jmp .Lrun_common
.Lrun_file_with_repository:
    mov ebp, {spawn_repository}
    jmp .Lrun_common
.Lrun_file_with_display:
    mov ebp, {spawn_display}
    jmp .Lrun_common
.Lrun_disk_file:
    mov ebp, {spawn_disk}
.Lrun_common:
    cmp r10, r11
    je .Lusage
    mov r12, r10
    mov r13, r10
.Lfind_run_arguments:
    cmp r13, r11
    je .Lfind_executable
    cmp byte ptr [r13], ' '
    je .Lend_executable_name
    inc r13
    jmp .Lfind_run_arguments
.Lend_executable_name:
    mov byte ptr [r13], 0
.Lskip_run_spaces:
    inc r13
    cmp byte ptr [r13], ' '
    je .Lskip_run_spaces
.Lfind_executable:
    cmp ebp, {spawn_disk}
    je .Lexecute_disk
    cmp ebp, {spawn_package}
    je .Lexecute_disk
    mov r8d, 1
.Lsearch_next:
    call .Lread_name
    test eax, eax
    jnz .Lnot_found
    mov rsi, r12
    lea rdi, [rip + .Lname]
    call .Lsame
    je .Lexecute
    inc r8d
    cmp r8d, {file_limit}
    jb .Lsearch_next
    jmp .Lnot_found
.Lexecute:
    cmp r13, r11
    jne .Lexecute_with_arguments
    cmp ebp, {spawn_args}
    jne .Lexecute_with_arguments
    mov eax, {spawn}
    mov rdi, r8
    xor esi, esi
    int {control}
    jmp .Lspawn_reply
.Lexecute_with_arguments:
    mov rcx, r11
    sub rcx, r13
    cmp rcx, {argument_bytes}
    ja .Linvalid_arguments
    mov rdx, rcx
    sub rsp, {argument_bytes}
    mov rdi, rsp
    mov rsi, r13
    cld
    rep movsb
    mov eax, ebp
    mov rdi, r8
    mov rsi, rsp
    int {control}
    add rsp, {argument_bytes}
    jmp .Lspawn_reply
.Lexecute_disk:
    mov r8, r12
.Ldisk_name_size:
    cmp byte ptr [r8], 0
    je .Ldisk_packet
    inc r8
    jmp .Ldisk_name_size
.Ldisk_packet:
    sub r8, r12
    cmp r8, {name_limit}
    ja .Linvalid_disk_name
    mov rdx, r11
    sub rdx, r13
    cmp rdx, {argument_bytes}
    ja .Linvalid_arguments
    sub rsp, {disk_packet_bytes}
    mov rdi, rsp
    mov rsi, r12
    mov rcx, r8
    cld
    rep movsb
    mov rsi, r13
    mov rcx, rdx
    rep movsb
    mov eax, ebp
    mov rdi, rsp
    mov rsi, r8
    int {control}
    add rsp, {disk_packet_bytes}
    cmp eax, {file_missing}
    jne .Ldisk_spawn_status
    cmp ebp, {spawn_package}
    je .Lpackage_missing
    jmp .Lnot_found
.Ldisk_spawn_status:
    cmp eax, {invalid_file_name}
    je .Linvalid_disk_name
    cmp eax, {disk_unavailable}
    je .Ldisk_no_device
    cmp eax, {disk_invalid}
    je .Ldisk_bad_data
.Lspawn_reply:
    cmp eax, {package_dependency_unsatisfied}
    je .Lpackage_unmet
    cmp eax, {bad_argument}
    je .Linvalid_arguments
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

// Split the package subcommand at its first space.
.Lpackage_command:
    cmp r10, r11
    je .Lpackage_usage
    mov rsi, r10
.Lpackage_word:
    cmp r10, r11
    je .Lpackage_dispatch
    cmp byte ptr [r10], ' '
    je .Lpackage_split
    inc r10
    jmp .Lpackage_word
.Lpackage_split:
    mov byte ptr [r10], 0
.Lpackage_skip_space:
    inc r10
    cmp byte ptr [r10], ' '
    je .Lpackage_skip_space
.Lpackage_dispatch:
    lea rdi, [rip + .Lpkg_list]
    call .Lsame
    je .Lpackage_list
    lea rdi, [rip + .Lpkg_install]
    call .Lsame
    je .Lpackage_install
    lea rdi, [rip + .Lpkg_update]
    call .Lsame
    je .Lpackage_update
    lea rdi, [rip + .Lpkg_remove]
    call .Lsame
    je .Lpackage_remove
    lea rdi, [rip + .Lrun]
    call .Lsame
    jne .Lpackage_usage
    mov ebp, {spawn_package}
    jmp .Lrun_common
.Lpackage_list:
    cmp r10, r11
    jne .Lpackage_usage
    sub rsp, {package_list_bytes}
    mov eax, {package}
    mov edi, {package_list}
    mov rsi, rsp
    mov edx, {package_list_bytes}
    int {control}
    test eax, eax
    jnz .Lpackage_list_done
    test rdx, rdx
    jz .Lpackage_list_done
    mov rbx, rsp
    call .Lprint
    add rsp, {package_list_bytes}
    jmp .Lprompt
.Lpackage_list_done:
    add rsp, {package_list_bytes}
    test eax, eax
    jnz .Lstorage_failure
    lea rbx, [rip + .Lpackage_empty_text]
    jmp .Lmessage
.Lpackage_install:
    mov ebp, {package_install}
    jmp .Lpackage_mutation
.Lpackage_update:
    mov ebp, {package_update}
    jmp .Lpackage_mutation
.Lpackage_remove:
    mov ebp, {package_remove}
.Lpackage_mutation:
    mov rdx, r11
    sub rdx, r10
    jz .Lpackage_usage
    cmp rdx, {name_limit}
    ja .Linvalid_disk_name
    sub rsp, {name_limit}
    mov rdi, rsp
    mov rsi, r10
    mov rcx, rdx
    cld
    rep movsb
    mov eax, {package}
    mov edi, ebp
    mov rsi, rsp
    int {control}
    add rsp, {name_limit}
    cmp eax, {invalid_executable}
    je .Linvalid_elf
    cmp eax, {file_exists}
    je .Lpackage_exists
    cmp eax, {package_not_installed}
    je .Lpackage_missing
    cmp eax, {package_version_not_newer}
    je .Lpackage_stale
    cmp eax, {package_dependency_unsatisfied}
    je .Lpackage_unmet
    cmp eax, {package_dependency_cycle}
    je .Lpackage_cycle
    cmp eax, {package_required}
    je .Lpackage_required
    cmp eax, {file_missing}
    jne .Lpackage_mutation_status
    cmp ebp, {package_remove}
    je .Lpackage_missing
.Lpackage_mutation_status:
    test eax, eax
    jnz .Lstorage_failure
    lea rbx, [rip + .Lpackage_installed_text]
    cmp ebp, {package_install}
    je .Lmessage
    lea rbx, [rip + .Lpackage_updated_text]
    cmp ebp, {package_update}
    je .Lmessage
    lea rbx, [rip + .Lpackage_removed_text]
    jmp .Lmessage
.Lpackage_usage:
    lea rbx, [rip + .Lpackage_usage_text]
    jmp .Lmessage
.Lpackage_missing:
    lea rbx, [rip + .Lpackage_missing_text]
    jmp .Lmessage
.Lpackage_exists:
    lea rbx, [rip + .Lpackage_exists_text]
    jmp .Lmessage
.Lpackage_stale:
    lea rbx, [rip + .Lpackage_stale_text]
    jmp .Lmessage

.Lpackage_unmet:
    lea rbx, [rip + .Lpackage_unmet_text]
    jmp .Lmessage
.Lpackage_cycle:
    lea rbx, [rip + .Lpackage_cycle_text]
    jmp .Lmessage
.Lpackage_required:
    lea rbx, [rip + .Lpackage_required_text]
    jmp .Lmessage

.Lsave:
    cmp r10, r11
    je .Lsave_usage
    mov edi, {storage_begin}
    call .Lstage_bytes
    test eax, eax
    jnz .Lstorage_failure
    mov edi, {storage_commit}
    xor esi, esi
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    lea rbx, [rip + .Lsaved_text]
    jmp .Lmessage

// Stage the bytes between R10 and R11. EDI selects note or file staging.
.Lstage_bytes:
    mov r8, r11
    sub r8, r10
    mov rsi, r8
    call .Ldisk_control
    test eax, eax
    jnz .Lreturn
    xor r9d, r9d
.Lappend_byte:
    movzx esi, byte ptr [r10 + r9]
    mov edi, {storage_append}
    call .Ldisk_control
    test eax, eax
    jnz .Lreturn
    inc r9d
    cmp r9, r8
    jb .Lappend_byte
    ret

.Lload:
    cmp r10, r11
    jne .Lunknown
    mov edi, {storage_load}
    xor esi, esi
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
.Lshow_loaded:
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

.Lfiles:
    cmp r10, r11
    jne .Lunknown
    mov edi, {files_list}
    xor esi, esi
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    lea rbx, [rip + .Lno_files_text]
    test rdx, rdx
    jz .Lmessage
    mov r8, rdx
    xor r9d, r9d
.Lfiles_next:
    xor r10d, r10d
.Lfile_name_byte:
    mov edi, {files_name}
    mov rsi, r9
    shl rsi, 8
    or rsi, r10
    call .Ldisk_control
    test eax, eax
    jnz .Lstorage_failure
    test dl, dl
    jz .Lfile_name_end
    movzx edi, dl
    call .Lwrite_byte
    inc r10d
    jmp .Lfile_name_byte
.Lfile_name_end:
    call .Lnewline
    inc r9d
    cmp r9, r8
    jb .Lfiles_next
    jmp .Lprompt

.Lwrite_file:
    lea rbx, [rip + .Lwrite_usage_text]
    cmp r10, r11
    je .Lmessage
    mov r13d, {files_write}
    jmp .Lfile_command
.Lappend_file:
    lea rbx, [rip + .Lappend_usage_text]
    cmp r10, r11
    je .Lmessage
    mov r13d, {files_append}
    jmp .Lfile_command
.Lcat_file:
    lea rbx, [rip + .Lcat_usage_text]
    cmp r10, r11
    je .Lmessage
    mov r13d, {files_read}
    jmp .Lfile_command
.Lremove_file:
    lea rbx, [rip + .Lrm_usage_text]
    cmp r10, r11
    je .Lmessage
    mov r13d, {files_remove}
.Lfile_command:
    mov edi, {files_begin}
    call .Lstage_bytes
    test eax, eax
    jnz .Lstorage_failure
    mov edi, r13d
    xor esi, esi
    call .Ldisk_control
    cmp eax, {bad_argument}
    je .Lmessage
    test eax, eax
    jnz .Lstorage_failure
    cmp r13d, {files_read}
    je .Lshow_loaded
    lea rbx, [rip + .Lappended_text]
    cmp r13d, {files_append}
    je .Lmessage
    lea rbx, [rip + .Lwritten_text]
    cmp r13d, {files_write}
    je .Lmessage
    lea rbx, [rip + .Lremoved_text]
    jmp .Lmessage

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
    lea rbx, [rip + .Lfile_missing_text]
    cmp eax, {file_missing}
    je .Lmessage
    lea rbx, [rip + .Ldisk_full_text]
    cmp eax, {directory_full}
    je .Lmessage
    lea rbx, [rip + .Linvalid_file_name_text]
    cmp eax, {invalid_file_name}
    je .Lmessage
    lea rbx, [rip + .Lfile_too_long_text]
    cmp eax, {file_too_long}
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
    cmp r10, r11
    jne .Lunknown
    lea rbx, [rip + .Lhelp_text]
    jmp .Lmessage
.Lusage:
    lea rbx, [rip + .Lusage_text]
    cmp ebp, {spawn_args}
    je .Lmessage
    cmp ebp, {spawn_package}
    je .Lpackage_usage
    lea rbx, [rip + .Lrun_disk_usage_text]
    cmp ebp, {spawn_disk}
    je .Lmessage
    lea rbx, [rip + .Lrun_net_usage_text]
    cmp ebp, {spawn_udp}
    je .Lmessage
    lea rbx, [rip + .Lrun_tcp_usage_text]
    cmp ebp, {spawn_tcp}
    je .Lmessage
    lea rbx, [rip + .Lrun_repository_usage_text]
    cmp ebp, {spawn_repository}
    je .Lmessage
    lea rbx, [rip + .Lrun_desktop_usage_text]
    cmp ebp, {spawn_display}
    je .Lmessage
    lea rbx, [rip + .Lrun_write_usage_text]
    jmp .Lmessage
.Linvalid_disk_name:
    lea rbx, [rip + .Linvalid_file_name_text]
    jmp .Lmessage
.Ldisk_no_device:
    lea rbx, [rip + .Ldisk_unavailable_text]
    jmp .Lmessage
.Ldisk_bad_data:
    lea rbx, [rip + .Ldisk_invalid_text]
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
.Linvalid_arguments:
    lea rbx, [rip + .Linvalid_arguments_text]
    jmp .Lmessage
.Lstart_failed:
    lea rbx, [rip + .Lstart_failed_text]
    jmp .Lmessage
.Lchild_exited:
    lea rbx, [rip + .Lchild_exited_text]
    jmp .Lmessage
.Lchild_failed:
    lea rbx, [rip + .Lchild_failed_text]
    jmp .Lchild_detail
.Lchild_faulted:
    lea rbx, [rip + .Lchild_faulted_text]
.Lchild_detail:
    call .Lprint
    lea rbx, [rip + .Lhex_digits]
    mov r12d, 16
.Lchild_digit:
    rol rsi, 4
    mov eax, esi
    and eax, 0xf
    movzx edi, byte ptr [rbx + rax]
    call .Lwrite_byte
    dec r12d
    jnz .Lchild_digit
    call .Lnewline
    jmp .Lprompt
.Lmessage:
    call .Lprint
    jmp .Lprompt
.Lleave:
    cmp r10, r11
    jne .Lunknown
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
.Lrun_write: .asciz "run-write"
.Lrun_net: .asciz "run-net"
.Lrun_tcp: .asciz "run-tcp"
.Lrun_repository: .asciz "run-repo"
.Lrun_desktop: .asciz "run-desktop"
.Lrun_disk: .asciz "run-disk"
.Lpkg: .asciz "pkg"
.Lpkg_list: .asciz "list"
.Lpkg_install: .asciz "install"
.Lpkg_remove: .asciz "remove"
.Lpkg_update: .asciz "update"
.Lpackage_usage_text: .asciz "Usage: pkg list | install <file> | update <file> | run <name> [args] | remove <name>\n"
.Lpackage_empty_text: .asciz "No installed packages.\n"
.Lpackage_installed_text: .asciz "Package installed.\n"
.Lpackage_updated_text: .asciz "Package updated.\n"
.Lpackage_stale_text: .asciz "Package version is not newer.\n"
.Lpackage_unmet_text: .asciz "Package dependency missing or too old.\n"
.Lpackage_cycle_text: .asciz "Package dependency cycle.\n"
.Lpackage_required_text: .asciz "Package is required by another package.\n"
.Lpackage_removed_text: .asciz "Package removed.\n"
.Lpackage_missing_text: .asciz "Package not found.\n"
.Lpackage_exists_text: .asciz "Package already installed.\n"
.Lsave_command: .asciz "save"
.Lload_command: .asciz "load"
.Lfiles_command: .asciz "files"
.Lwrite_command: .asciz "write"
.Lappend_command: .asciz "append"
.Lcat_command: .asciz "cat"
.Lrm_command: .asciz "rm"
.Lbanner: .asciz "NovaOS user shell. Type help for commands.\n"
.Lprompt_text: .asciz "nova$ "
.Lhelp_text: .asciz "ls          List executables\nrun <name> [args]  Run an ELF file\nrun-disk <name> [args]  Run a disk ELF or package\npkg         Manage local packages\nrun-write <name> [args]  Run with file write access\nrun-net <name> [args]  Run with UDP access to the configured peer\nrun-tcp <name> [args]  Run with TCP access to the configured peer\nrun-repo <name> [args]  Run with TCP and package staging access\nrun-desktop <name> [args]  Run with the screen and input\nsave <text> Save a note to the data disk\nload        Display the saved note\nfiles       List saved files\nwrite <name> <text>  Write a text file\nappend <name> <text> Add a line to a text file\ncat <name>  Display a text file\nrm <name>   Remove a text file\nexit        Return to the boot console\n"
.Lusage_text: .asciz "Usage: run <name> [args]\n"
.Lrun_write_usage_text: .asciz "Usage: run-write <name> [args]\n"
.Lrun_net_usage_text: .asciz "Usage: run-net <name> [args]\n"
.Lrun_repository_usage_text: .asciz "Usage: run-repo <name> [args]\n"
.Lrun_desktop_usage_text: .asciz "Usage: run-desktop <name> [args]\n"
.Lrun_tcp_usage_text: .asciz "Usage: run-tcp <name> [args]\n"
.Lrun_disk_usage_text: .asciz "Usage: run-disk <name> [args]\n"
.Lsave_usage_text: .asciz "Usage: save <text>\n"
.Lsaved_text: .asciz "Saved.\n"
.Lno_files_text: .asciz "No saved files.\n"
.Lwritten_text: .asciz "Written.\n"
.Lappended_text: .asciz "Appended.\n"
.Lremoved_text: .asciz "Removed.\n"
.Lwrite_usage_text: .asciz "Usage: write <name> <text>\n"
.Lappend_usage_text: .asciz "Usage: append <name> <text>\n"
.Lcat_usage_text: .asciz "Usage: cat <name>\n"
.Lrm_usage_text: .asciz "Usage: rm <name>\n"
.Lfile_missing_text: .asciz "Saved file not found.\n"
.Ldisk_full_text: .asciz "File directory full.\n"
.Linvalid_file_name_text: .asciz "Invalid file name.\n"
.Lfile_too_long_text: .asciz "File too long.\n"
.Ldisk_unavailable_text: .asciz "Data disk unavailable.\n"
.Ldisk_empty_text: .asciz "No saved note.\n"
.Ldisk_invalid_text: .asciz "Invalid data disk or record.\n"
.Ldisk_failure_text: .asciz "Storage request failed.\n"
.Lunknown_text: .asciz "Unknown command. Type help for commands.\n"
.Linvalid_text: .asciz "Invalid or too long command.\n"
.Lnot_found_text: .asciz "File not found.\n"
.Linvalid_arguments_text: .asciz "Invalid program arguments.\n"
.Linvalid_elf_text: .asciz "Invalid executable.\n"
.Lstart_failed_text: .asciz "Could not start program.\n"
.Lchild_exited_text: .asciz "Program exited.\n"
.Lchild_failed_text: .asciz "Program returned an error. Status 0x"
.Lchild_faulted_text: .asciz "Program faulted. Vector 0x"
.Lhex_digits: .ascii "0123456789abcdef"
.Lerase: .byte 8, ' ', 8, 0

.section .data.user,"aw"
    .byte 0
.section .bss.user,"aw",@nobits
.Lline: .zero LINE_LIMIT + 1
.Lname: .zero {name_limit} + 1
