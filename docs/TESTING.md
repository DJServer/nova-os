# Testing NovaOS

Run `cargo xtask check` to enforce rustfmt and Clippy with warnings denied on host targets and all freestanding configurations. Run `cargo xtask test` to exercise map validation, allocation, mailbox behavior, ELF, RAM filesystem parsing and disk record recovery on the host, then boot thirty times with fresh firmware variables. Each guest enters the bootstrap paging root, installs the kernel TSS and verifies its scratch mapping. The smoke build also exhausts the allocator after accounting for paging and scratch frames.

| Guest | Expected evidence | QEMU exit |
| --- | --- | --- |
| Smoke, 128 MiB | Matching banner and map, exact frame sequence across usable ranges and exhaustion after the reported count | 33 |
| Same smoke image, 256 MiB | Same checks, with usable memory growing by 128 MiB within a 1 MiB allowance for firmware overhead | 33 |
| Panic probe, 128 MiB | Panic diagnostic with the probe's specific reason after switching CR3 | 35 |
| Text write, 128 MiB | Page fault with error `0x3` and CR2 matching the protected text address | 37 |
| Old direct map, 128 MiB | Page fault with error `0x0` and CR2 matching the old alias of the paging root | 37 |
| Data execution, 128 MiB | Page fault with error `0x11`, with saved RIP and CR2 both matching the data address | 37 |
| Unmapped scratch, 128 MiB | Read the mapped page, remove it and verify error `0x0` with CR2 equal to the scratch address on a subsequent read | 37 |
| Scratch execution, 128 MiB | Instruction fetch from a live writable scratch mapping faults with error `0x11`, with saved RIP and CR2 equal to the scratch address | 37 |
| Double fault, 128 MiB | An unmapped stack guard prevents page-fault delivery. The CPU reports vector 8, error `0x0` and an exception frame inside the emergency stack. | 39 |
| Task isolation and service reply, 128 MiB | Both tasks enter at the ELF entry, see the initialized data and zero BSS, and use distinct roots, stacks and writable data. Existing IPC assertions include request 41 and reply 42. | 41 |
| User reads kernel, 128 MiB | A read of the kernel page faults at CPL 3 with error `0x5` and a frame on the RSP0 stack. | 43 |
| Service fault, 128 MiB | The service takes vector 6 after receiving request 41. The client resumes, sees closed on the reply mailbox, and exits. | 45 |
| Service restart, 128 MiB | After a vector 6 fault, the client sees closed and restarts the service on the same six physical frames with fresh data and BSS. Both tasks reject old handles, the new mailboxes start empty, and the new service returns 100 for request 99. The client resumes on its original root and verifies the restart limit. | 47 |
| User writes ELF text, 128 MiB | The user write faults with error `0x7`, CR2 equal to the ELF entry and a frame on RSP0. | 43 |
| User executes ELF data, 128 MiB | Instruction fetch from initialized data faults with error `0x15`, saved RIP and CR2 equal to the data address and a frame on RSP0. | 43 |
| Invalid user ELF, 128 MiB | Replace the FAT module with a short invalid file. The kernel reports an unsupported ELF header before creating any task. | 49 |
| User floating-point state, 128 MiB | The first user task's FNINIT raises vector 7 and both sets of private frames are retired. | 37 |
| Timer scheduling, 128 MiB | CPU-bound client and service alternate under IRQ0 while preserving registers, flags, private data and stacks. The service exits and the client resumes with reply 42. | 51 |
| Blocking IPC delivery, 128 MiB | The service sleeps waiting for request 41 and the client sleeps waiting for reply 42. Both resume with their saved stack, flags and registers. The client also checks denial and Would block. | 53 |
| Blocking IPC service fault, 128 MiB | A user fault wakes the client with Closed. The replacement reuses the service root, rejects stale handles and wakes the client with reply 100 to request 99. | 53 |
| Blocking IPC cancellation, 128 MiB | When the client exits, the service's rights are revoked and its pending wait is removed without resuming the service. | 53 |
| Two service pairs, 128 MiB | Four distinct roots and private stacks and data. The first service faults and returns after restart with reply 100. The second finishes its in-flight request 59 with reply 118 on generation 1. Cross-pair handles are denied. | 55 |
| Console run, 128 MiB | Reject invalid input. Run hello, both demo pairs and three increment requests. Verify launcher waits and frame reuse. Run `init` and verify directional IPC grants, unrelated caller denial, revocation of a faulted worker's pending reply, fresh handles and reply 42 after replacement. Check that the original health service continues across the restart. End with `halt`. | 59 |
| Console recovery, 128 MiB | Inject two user-mode page faults per demo. Both runs retire all four tasks and return to the prompt. The second demo reuses 24 frames. An increment client fault also retires its unstarted service and returns to the prompt. End with `halt`. | 59 |
| Console halt, 128 MiB | Explicit `halt` stops at the prompt before any task starts. | 59 |
| Console rejects hello, 128 MiB | A malformed second module is unavailable to the direct command and launcher. The demo and `init` use their validated ELF and return to the same prompt. End with `halt`. | 59 |
| Launcher child fault, 128 MiB | Both children take vector 6 in user mode. The launcher verifies two fault results and exits normally. The console returns and `halt` stops the guest. | 59 |
| User shell, 128 MiB | List the RAM filesystem, recover from invalid terminal input, reject absent and malformed ELFs, report exception vector 6 and the full status 0xfedcba9876543210 from a three-segment ELF larger than 64 KiB that uses multiple leaf tables and directories. Verify initialized data, fresh BSS and reuse of twelve private frames. Reject writes to text and read-only data and execution from writable data. Grow the large ELF’s heap, check zeros and existing contents across growth, verify that an over-limit request preserves the next allocation, and check heap NX and absent pages. Reclaim the heap on both exit and fault, then launch a legacy program. Loading a note reports that the disk is unavailable. Exit to the boot console and halt. | 59 |
| Storage write, 128 MiB | Attach a fresh data disk. Save two notes. Create, overwrite, append lines to, list and remove named files, and reject invalid or missing names. Exit the shell and halt the first guest. | 59 |
| Storage read, 128 MiB | Attach the same data disk to a new QEMU process with fresh firmware variables. Read the latest note and the file whose three lines exceed the old 64-byte limit. Confirm the deleted entry stays absent and verify that a shell child is denied storage access. Exit the shell and halt. | 59 |

The user-mode probes also require each retired task to return all its frames under the bootstrap root. The kernel allocates those exact frames again and reads all words before applying the normal first-map clear, then returns them to the pool. The permission probes must also reclaim the unstarted service.

The test guest uses isa-debug-exit values from `0x10` through `0x1d`, with `0x1c` unused. QEMU reports twice the value plus one. Each run has a 60-second deadline. The supervisor kills and reaps overdue guests and rejects unexpected exits or serial results. Inspect `target/genesis/*.serial` after failures. For the ordinary image, the QEMU monitor's `info registers` reports the final CR3, task register, kernel stack address, CPL 0, HLT and cleared IF.

The scheduler, blocking IPC and two-pair tests use QEMU's instruction-driven virtual clock so the number of guest instructions between timer deadlines does not depend on host speed. The scheduler test requires at least five alternating IRQ0 switches and verifies the roots and interrupted user RIPs. The IPC tests verify the order of waits, wakes, cancellation and revocation. See the [QEMU invocation reference](https://www.qemu.org/docs/master/system/invocation.html).

GitHub Actions runs the same commands on an Ubuntu 24.04 x86_64 runner. For a local reproduction comparison, run `cargo xtask image` in two fresh checkouts with the same tool versions and compare SHA-256 of both ELFs and the raw image. The memory numbers can vary with firmware and kernel size, so tests check relationships and bounds.

Run `cargo xtask release` for production acceptance. It checks that the FAT volume contains the built ELFs, boots the ordinary image and checks both replies, all four task exits and the final halted CPU state. It keeps `target/genesis/release.serial` and `target/genesis/release.monitor`. CI rebuilds the ZIP from a clean source archive, compares the bytes and uploads the checked bundle and logs. See the [first prototype acceptance guide](milestones/016-prototype.md).

For Milestone 002, an optimized native Rust 1.100.1 build on an Apple M3 Pro (macOS 27.2.1, arm64) timed allocation across 16 usable extents of 4096 frames each, separated by equally sized bootloader-reclaimable extents. The median of 31 complete passes was 2.69 ns per issued frame (range 2.68–3.55 ns). Timing excludes map construction and validation. The result includes the loop and optimizer barriers and measures native host code. In that build the allocator state was 48 bytes. The x86_64 kernel ELF contains 96 KiB of BSS for its copy of the descriptor array.
