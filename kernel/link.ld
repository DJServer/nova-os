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
  /* The BSP's kernel stack, above a guard page that the kernel's page
     tables leave unmapped, so an overflow faults instead of overwriting
     kernel data (docs/adr/kernel-terminal-input.md). */
  .kernel_stack (NOLOAD) : {
    __nova_kernel_stack_guard = .;
    . += 4096;
    __nova_kernel_stack_bottom = .;
    . += 256 * 1024;
    __nova_kernel_stack_top = .;
  } :data
  .double_fault_stack (NOLOAD) : {
    __nova_double_fault_guard = .;
    . += 4096;
    __nova_double_fault_stack_bottom = .;
    . += 16 * 1024;
    __nova_double_fault_stack_top = .;
  } :data
  __nova_kernel_end = .;
  ASSERT(__nova_double_fault_stack_top == __nova_kernel_end, "unexpected sections after the emergency stack")
  /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
