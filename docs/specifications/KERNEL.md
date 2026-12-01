# Kernel startup

The x86_64-unknown-none release binary uses no_std, no_main and aborting panic semantics. Limine calls the System V entry symbol _start on its prepared stack. Startup assumes ring zero, a single active CPU and masked interrupts. The build uses static relocation and the kernel code model.

Entry initializes COM1, prints the Cargo package version and architecture, copies the boot memory map into kernel storage and initializes the frame allocator. It reports the map size, usable bytes and frame capacity. Output uses core::fmt with a stack-local writer. UART waits have a finite polling budget per byte. Failure of a normal write or an invalid handoff reaches the panic handler. Panic reinitializes the UART, attempts one diagnostic and halts even if transmission fails. Production halt executes CLI and HLT in a loop.

Only the smoke build exhausts the allocator. Test builds enable port-based emulator termination. Interrupt dispatch and scheduling remain future work.
