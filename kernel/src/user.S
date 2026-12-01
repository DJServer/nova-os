.section .user.text,"ax"
.if {kernel_read}
    movabs rax, 0xffffffff80000000
    mov al, byte ptr [rax]
.else
    mov dword ptr [rsp - 4], 0x4e4f5641
    mov eax, dword ptr [rsp - 4]
.endif
    int 0x80
    ud2
