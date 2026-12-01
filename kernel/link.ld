ENTRY(_start)
PHDRS {
  requests PT_LOAD FLAGS(6);
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
  user_text PT_LOAD FLAGS(5);
  user_stack PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0xffffffff80000000;
  __nova_kernel_start = .;
  .requests : {
    KEEP(*(.requests.start))
    KEEP(*(.requests.body))
    KEEP(*(.requests.end))
  } :requests
  . = ALIGN(4096);
  __nova_text_start = .;
  .text : { *(.text .text.*) } :text
  . = ALIGN(4096);
  __nova_rodata_start = .;
  .rodata : { *(.rodata .rodata.*) } :rodata
  . = ALIGN(4096);
  __nova_data_start = .;
  .data : { *(.data .data.*) *(.got .got.*) } :data
  .bss : { *(.bss .bss.*) *(COMMON) } :data
  . = ALIGN(4096);
  .double_fault_stack (NOLOAD) : {
    __nova_double_fault_guard = .;
    . += 4096;
    __nova_double_fault_stack_bottom = .;
    . += 16 * 1024;
  } :data
  .user_text : {
    __nova_user_image = .;
    KEEP(*(.user.text))
    . = ALIGN(4096);
  } :user_text
  .user_stack (NOLOAD) : {
    . += 4096;
    __nova_kernel_end = .;
  } :user_stack
  ASSERT(SIZEOF(.user_text) == 4096, "user image must fit one code page")
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
