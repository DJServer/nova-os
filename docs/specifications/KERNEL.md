# Kernel startup

The x86_64-unknown-none release binary uses no_std, no_main and aborting panic semantics. Limine calls the System V entry symbol _start on its prepared stack. Startup assumes ring zero, a single active CPU and masked interrupts. The build uses static relocation and the kernel code model.

Entry initializes COM1, installs the kernel's GDT, IDT and TSS, copies the boot memory map, and initializes the frame allocator. It builds private page tables, enters a 64 KiB kernel-owned stack and reloads CR3. The new entry verifies CR3 and the task register before taking ownership of the boot state from its kernel-owned slot. It checks temporary mapping and remapping of two freshly allocated frames. It runs at ring zero with maskable interrupts disabled. UART waits have a finite polling budget per byte.

The IDT covers the 32 CPU exception vectors. Vector 8 uses IST1 and its dedicated 16 KiB emergency stack. Other vectors use the current stack at CPL 0 and the TSS RSP0 stack on entry from CPL 3. Assembly normalizes the vector and error code and enters a non-returning System V handler. The ordinary diagnostic contains the vector, error code and saved RIP, with CR2 for page faults. The double-fault diagnostic contains the normalized exception frame address on the emergency stack, since the saved RIP is undefined for this fault. The panic and exception paths attempt one diagnostic and execute the production CLI/HLT loop, or signal a test exit when enabled.

The ordinary boot enters a built-in user payload with IRETQ, cleared general-purpose registers and a separate user stack. The terminal handler checks the saved CPL and that its exception frame is inside the kernel stack. The payload uses one DPL-3 test gate at vector 0x80. CPU exception gates remain DPL 0.
