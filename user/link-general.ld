ENTRY(_start)
PHDRS {
  text PT_LOAD FLAGS(5);
  rodata PT_LOAD FLAGS(4);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0x5ff000;
  .text : { KEEP(*(.text.entry)) *(.text .text.*) } :text
  . = 0x800000;
  .rodata : { KEEP(*(.rodata.probe)) *(.rodata .rodata.*) } :rodata
  . = 0x42000000;
  .data : { KEEP(*(.data.user)) *(.data .data.*) *(.got .got.*) } :data
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } :data
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
