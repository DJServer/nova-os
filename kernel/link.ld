ENTRY(_start)
PHDRS {
  requests PT_LOAD FLAGS(6);
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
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
  .text : { *(.text .text.*) } :text
  . = ALIGN(4096);
  .rodata : { *(.rodata .rodata.*) } :rodata
  . = ALIGN(4096);
  .data : { *(.data .data.*) *(.got .got.*) } :data
  .bss : { *(.bss .bss.*) *(COMMON) } :data
  __nova_kernel_end = ALIGN(4096);
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
