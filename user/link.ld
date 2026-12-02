ENTRY(_start)
PHDRS {
  text PT_LOAD FLAGS(5);
  data PT_LOAD FLAGS(6);
}
SECTIONS {
  . = 0x400000;
  .text : { KEEP(*(.text.entry)) *(.text .text.*) *(.rodata .rodata.*) } :text
  ASSERT(SIZEOF(.text) <= 4096, "user text exceeds one page")
  . = 0x401000;
  .data : { *(.data .data.*) } :data
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } :data
  ASSERT(. <= 0x402000, "user data exceeds one page")
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
