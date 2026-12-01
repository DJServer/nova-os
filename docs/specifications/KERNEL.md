# Kernel startup

The x86_64-unknown-none release binary uses no_std, no_main and aborting panic semantics. Limine calls the System V entry symbol _start on its prepared stack. Startup assumes ring zero, a single active CPU and masked interrupts. The build uses static relocation and the kernel code model.

Entry initializes COM1, installs the kernel's GDT and IDT, copies the boot memory map, and initializes the frame allocator. It builds private page tables, enters a 64 KiB kernel-owned stack and reloads CR3. The new entry verifies CR3 and takes ownership of the boot state from its kernel-owned slot. It checks temporary mapping and remapping of two freshly allocated frames. It runs at ring zero with maskable interrupts disabled. UART waits have a finite polling budget per byte.

The IDT covers the 32 CPU exception vectors. Assembly normalizes the vector and error code and enters a non-returning System V handler. The handler logs the vector, error code and saved RIP, with CR2 for page faults. The handler requires a working kernel stack. An emergency exception stack and recoverable exceptions are separate milestones. The panic and exception paths attempt one diagnostic and execute the production CLI/HLT loop, or signal a test exit when enabled.
