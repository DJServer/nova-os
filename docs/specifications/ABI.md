# ABI boundaries

The pinned Limine x86_64 handoff supplies the memory map, kernel base, direct-map offset and user ELF. `nova_abi::Region` represents the memory descriptor layout. The boot crate owns the response headers, pointer array access and assembly request records.

The experimental user ABI starts the task at the ELF entry with its task ID in RDI and its connection generation in RDX. Demo tasks 1 and 2 are the increment client and service. Demo tasks 3 and 4 are the doubling client and service. Startup sets RSP to the 16-byte-aligned address 0x404000 and clears the remaining general-purpose registers. For the console's interactive increment client, RSI carries the request and RCX is 1. RCX is 2 for the launcher, 3 for `init`, 4 for the health service and 5 for the worker. Ordinary children start with RDX zero. A supervised worker starts with its IPC handle base in RDX and reads its request from its mailbox. The timer preserves the integer registers, instruction and stack pointers, and user flags. User operations that access floating-point or SIMD register state trap. The demonstration reports a test marker in EAX through interrupt vector 0x80, which completes the current task.

NovaOS loads little-endian x86_64 ELF64 ET_EXEC images with one to eight PT_LOAD program headers. Each segment supplies its own page-aligned virtual address in the range 0x10000 through 0xffffffff. Segments can be read-only, read/execute or read/write. The loader rejects overlapping virtual pages, overlapping nonempty file ranges, writable-executable pages, and collisions with the stack or guard page. The entry must be in the file-backed bytes of an executable segment. The loader zeroes memory beyond each segment's file-backed bytes.

The combined segment budget is 64 pages (256 KiB), including BSS and page rounding. The file may occupy up to 320 KiB. The stack stays at its existing ABI address. The previous fixed layouts still satisfy these rules. The loader supports statically linked executables without an interpreter or dynamic relocations. The repository includes a [linker script for separated segments](../../user/link-general.ld). See the [ELF program-loading specification](https://gabi.xinuos.com/elf/07-pheader.html).

The experimental mailbox gate uses interrupt vector 0x81. RAX selects send (1), nonblocking receive (2) or blocking receive (3). RDI carries the caller-local capability handle and RSI carries the word to send. On return, RAX contains the status and RDX contains the received word on a successful receive or zero otherwise. A blocking receive on an empty open mailbox yields to its runnable sender or returns Would block when the sender cannot run. The gate preserves the other general-purpose registers and restores the user flags and stack.

Vector 0x82 takes the operation in RAX and returns a status in RAX. Its target is the caller's paired service. Operation 0 dispatches the ready service and returns success to the client after the service stops. Operation 1 prepares a replacement after the first service stops and returns the new connection generation in RDX on success. Operation 2 makes the ready service runnable and returns success immediately. Each service generation can be started once. These operations require the client and a valid service state. Only successful operation 1 changes RDX. The gate restores the remaining general-purpose registers, user flags and stack.

Vector 0x83 writes one character from RDI and returns a status in RAX. The hello task, the interactive increment client, `init` and the services it spawns have this permission. It accepts printable ASCII and LF, which the kernel writes as CRLF. Status values are 0 for success, 1 for denied, 2 for an invalid value and 3 for an output error. Other registers, user flags and the stack are preserved.

Vector 0x84 is the task-control gate. RAX selects spawn (0), wait (1), yield (2) or grant IPC (3). For spawn, RDI selects the executable and RSI carries its startup argument. The launcher may spawn hello (1). `init` may spawn the health service (2) and worker (3), whose entry modes are in the validated demo ELF. Spawn returns the new child ID in RDX.

For wait, RDI selects the parent's child ID. RDX returns exited (0) or faulted (1). A successful wait consumes the result. A worker pending its first request returns busy. Child IDs are unique within the parent invocation. Yield is available to `init` and its children and returns the ID of the task it scheduled, or zero when the caller remains the only runnable task.

For grant IPC, `init` passes the pending worker's child ID in RDI. The gate returns the new handle base in RDX. The four endpoint handles for vector 0x81 are base + 0 for parent request send, base + 1 for parent reply receive, base + 2 for worker request receive and base + 3 for worker reply send.

RAX returns 0 for success, 1 for denied, 2 for an unknown executable or child, 3 for a busy task or unavailable slot or ID, 4 for insufficient frames, 5 for an unknown operation, 6 for an invalid executable and 7 for a console receive error. RDX is zero on error. The gate preserves the other registers, flags and stack except for RSI on a successful detailed wait.

The user shell has two further task-control operations. Operation 4 receives one COM1 byte into RDX while no child is live. Operation 5 takes a catalog index in RDI and a byte offset in RSI. It returns an ASCII name byte or zero at the end of the name. Catalog entries start at index 1 and the shell passes that index to spawn. The shell can echo Backspace through vector 0x83. A shell child can write printable ASCII and LF through vector 0x83 and exit through vector 0x80 with status in RAX. Zero reports normal exit. A nonzero status reports failure, and an exception reports a fault. The shell's wait receives 0 for normal exit, 1 for fault and 2 for a reported failure.

Detailed wait (operation 7) is available to the shell and also takes a child ID in RDI. On success RDX holds the same outcome as wait (1), and RSI holds the complete 64-bit exit status or the CPU exception vector. If the child is still running, the kernel supplies both values when it wakes the shell. A completed child retains both values until collected. Either wait operation consumes the result. Errors preserve RSI.

Heap growth (operation 8) is available to every user task. RDI gives the number of 4 KiB pages to add. On success RAX is zero and RDX is the first address of the added contiguous range. A count of zero returns the current heap end (and therefore the heap base before the first allocation). The base depends on the executable layout. The kernel provides up to 16 zero-filled pages per task, separate from the ELF segment budget. A request above the remaining limit returns bad argument (12). Allocation failure returns no memory (4). On error RDX is zero and the heap end is unchanged. The pages are private, writable and non-executable. A program can recycle space within the range. All remaining heap frames are released when its task exits or faults.

Heap shrink (operation 9) takes the number of 4 KiB pages to remove from the end of the current heap in RDI. On success RAX is zero and RDX is the new heap end. Zero pages reports the current end. A count above the current heap size returns bad argument (12) with zero in RDX. Remaining pages retain their contents. The returned pages become inaccessible and any subsequent growth supplies zero-filled memory.

Task-control operation 6 accesses the note on the separate data disk. Only the parent shell may call it while no child is live. RDI selects begin save (0), append byte (1), commit (2), load (3) or read byte (4). RSI holds the byte count, appended ASCII byte or read offset when required. Load returns the saved length in RDX, and read byte returns the requested byte. Commit succeeds after the full declared length has been staged and the device has completed its flush. Storage-specific status values in RAX are disk unavailable (8), disk I/O failure (9), empty disk (10), invalid header or record set (11) and invalid transfer argument (12).

Storage operations also include list files (5), read file name byte (6), begin file request (7), write file (8), read file (9) and remove file (10). Listing returns the file count in RDX. For a name byte, RSI holds the zero-based file index in the high bits and the byte offset in the low eight bits. RDX returns zero at the end of a name. A file request stages bytes with append byte (1). Write expects the name followed by a space and the text, while read and remove expect the name alone. Read returns the file length and makes the bytes available through operation 4. Further status values are file missing (13), directory full (14) and invalid file name (15).

Append line (11) stages the existing file name, a space and the line to add. The kernel inserts one LF before the appended text. A file's own length limit returns file too long (16). Directory full also covers the case where a bound on the combined packed size prevents the update. Read byte can return LF from a saved file.

| Status | Value |
| --- | --- |
| Success | 0 |
| Denied | 1 |
| Full | 2 |
| Empty | 3 |
| Closed | 4 |
| Invalid operation | 5 |
| Would block | 6 |
