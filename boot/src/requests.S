.section .requests.start,"aw"
.balign 8
.quad 0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9
.section .requests.body,"aw"
.balign 8
.quad 0xf9562b2d5c95a6c8, 0x6a7b384944536bdc
.global nova_base_revision
nova_base_revision: .quad 3
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x67cf3d9d378a806f, 0xe304acdfc50c3c62
.quad 0
.global nova_memory_response
nova_memory_response: .quad 0
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x71ba76863cc55f63, 0xb2644a48c516a487
.quad 0
.global nova_executable_address_response
nova_executable_address_response: .quad 0
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x48dcf1cb8ad2b852, 0x63984e959a98244b
.quad 0
.global nova_hhdm_response
nova_hhdm_response: .quad 0
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x3e7e279702be32af, 0xca1c4f3bd1280cee
.quad 0
.global nova_module_response
nova_module_response: .quad 0
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x9d5827dcd881dd75, 0xa3148604f6fab11b
.quad 0
.global nova_framebuffer_response
nova_framebuffer_response: .quad 0
.if {request_rsdp}
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0xc5e77b6b397e7b43, 0x27637845accdcf3c
.quad 0
.endif
.global nova_rsdp_response
nova_rsdp_response: .quad 0
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0x95a67b819a1b857e, 0xa0b61b723b6a73e0
.quad 0
.global nova_mp_response
nova_mp_response: .quad 0
# Flags: bit 0 asks the loader to enable x2APIC mode where the CPU has it.
.quad 1
# Executable file: its string field carries the boot entry's cmdline.
.quad 0xc7b1dd30df4c8b88, 0x0a82e883a194f07b, 0xad97e90e83f1ed67, 0x31eb5d1c5ff23b69
.quad 0
.global nova_executable_file_response
nova_executable_file_response: .quad 0
.section .requests.end,"aw"
.balign 8
.quad 0xadc0e0531bb10d03, 0x9572709f31764c62
