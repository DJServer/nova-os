ENTRY(_start)
PHDRS {
  text PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0x410000;
  .text : { KEEP(*(.text.entry)) *(.text .text.*) *(.rodata .rodata.*) } :text
  ASSERT(SIZEOF(.text) <= 16384, "user text exceeds four pages")
  . = 0x414000;
  .data : { *(.data .data.*) } :data
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } :data
  ASSERT(. <= 0x418000, "user data exceeds four pages")
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
