.section .user.text,"ax"
.if {kernel_read}
    movabs rax, 0xffffffff80000000
    mov al, byte ptr [rax]
.else
    cmp dword ptr [rsp - 4], 0
    jne .Lstack_contaminated
    cmp edi, 1
    jne .Lsecond_task
    mov dword ptr [rsp - 4], 0x4e4f5641
    mov eax, dword ptr [rsp - 4]
    jmp .Luser_exit
.Lsecond_task:
    mov dword ptr [rsp - 4], 0x4e4f5642
    mov eax, dword ptr [rsp - 4]
.endif
.Luser_exit:
    int 0x80
.Lstack_contaminated:
    ud2
