# Testing NovaOS

Run `cargo xtask check` to enforce rustfmt and Clippy with warnings denied on host targets and all freestanding configurations. Run `cargo xtask test` to exercise firmware table parsing, map validation, allocation, mailbox behavior, ELF, RAM filesystem parsing and disk record recovery on the host, then boot 89 times with fresh firmware variables. The table lists the guests up to Milestone 066. The storage and CPU startup suites described after it supply the Milestone 067–112 guests. Each guest enters the bootstrap paging root, installs the kernel TSS and verifies its scratch mapping. The smoke build also exhausts the allocator after accounting for paging and scratch frames.

| Guest | Expected evidence | QEMU exit |
| --- | --- | --- |
| Smoke, 128 MiB | Matching banner and map, exact frame sequence across usable ranges and exhaustion after the reported count; since Milestone 102 the recycled pool report, and every probed frame returned to the pool and reissued highest first | 33 |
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
| User floating-point state, 128 MiB | The client and service start with clean x87 and SSE state. They keep distinct x87 values, control words, XMM0, XMM15 and MXCSR through synchronous dispatch and IPC. | 41 |
| Timer scheduling, 128 MiB | CPU-bound client and service alternate under IRQ0 while preserving registers, flags, private data and stacks. The service exits and the client resumes with reply 42. | 51 |
| Blocking IPC delivery, 128 MiB | The service sleeps waiting for request 41 and the client sleeps waiting for reply 42. Both resume with their saved stack, flags and registers. The client also checks denial and Would block. | 53 |
| Blocking IPC service fault, 128 MiB | A user fault wakes the client with Closed. The replacement reuses the service root, rejects stale handles and wakes the client with reply 100 to request 99. | 53 |
| Blocking IPC cancellation, 128 MiB | When the client exits, the service's rights are revoked and its pending wait is removed without resuming the service. | 53 |
| Two service pairs, 128 MiB | Four distinct roots and private stacks and data. The first service faults and returns after restart with reply 100. The second finishes its in-flight request 59 with reply 118 on generation 1. Cross-pair handles are denied. | 55 |
| Console run, 128 MiB | Reject invalid input. Run hello, both demo pairs and three increment requests. Verify launcher waits and frame reuse. Run `init` and verify directional IPC grants, unrelated caller denial, revocation of a faulted worker's pending reply, fresh handles and reply 42 after replacement. Check that the original health service continues across the restart. Run `buffers` and verify shared-buffer grants, read-only and revocation faults, scrubbed reuse and revocation at the supervisor's exit. End with `halt`. | 59 |
| Console recovery, 128 MiB | Inject two user-mode page faults per demo. Both runs retire all four tasks and return to the prompt. The second demo reuses 24 frames. An increment client fault also retires its unstarted service and returns to the prompt. End with `halt`. | 59 |
| Console halt, 128 MiB | Run `net`, `net probe` and `net ipv4` without a Virtio adapter and confirm that the prompt returns. Explicit `halt` stops the guest before any task starts. | 59 |
| Virtio network probe, 128 MiB | Boot with the isolated QEMU backend. Read the root-bus PCI address, configured MAC and link up. Run `net probe` twice. Each invocation sends two ARP requests and checks the replies from the gateway. Halt from the same prompt. | 59 |
| Console rejects hello, 128 MiB | A malformed second module is unavailable to the direct command and launcher. The demo and `init` use their validated ELF and return to the same prompt. End with `halt`. | 59 |
| Launcher child fault, 128 MiB | Both children take vector 6 in user mode. The launcher verifies two fault results and exits normally. The console returns and `halt` stops the guest. | 59 |
| User shell, 128 MiB | List the RAM filesystem, recover from invalid terminal input, reject absent and malformed ELFs, report exception vector 6 and the full status 0xfedcba9876543210 from a three-segment ELF larger than 64 KiB that uses multiple leaf tables and directories. Verify initialized data, fresh BSS and reuse of twelve private frames. Reject writes to text and read-only data and execution from writable data. Grow the large ELF’s heap, check zeros and existing contents across growth, verify that an over-limit request preserves the next allocation, and check heap NX and absent pages. Shrink and regrow the heap, preserve data below the removed tail, reject over-shrink, and fault on a read of a previously written page after its release. Verify zero-fill on regrowth and reclaim the remaining heap on exit or fault. Launch a legacy program and verify that an argument launch receives its catalog name and two separate arguments on the aligned child stack. Reject a command with nine arguments. Use the Rust startup decoder and formatted console output to verify the argument launch, and check the typed console error for an invalid byte. Run the Rust heap example and verify aligned Box allocations, free-block reuse, Vec growth, a recoverable oversized request and return of the heap pages before task exit. Loading a note reports that the disk is unavailable. Exit to the boot console and halt. | 59 |
| Boot VFS, 128 MiB | Use the regular shell launcher to run an ELF that lists `/` and `/boot` and reads itself to EOF. Compare the guest byte count with the supplied ELF. Check typed errors for a parent segment, directory reads and missing entries. Relaunch and read the file again from offset zero. Exit the shell and halt. Run independently with `cargo xtask test-vfs`. | 59 |
| Storage write, 128 MiB | Attach a fresh data disk and check an empty listing from a child process. Save two notes. Create, overwrite, append lines to, list and remove named files, and reject invalid or missing names. Test a denied application write, allow a granted child to write, and confirm that the grant does not carry over to an ordinary launch after a writer faults. Replace the file and reject invalid text. Check that an ordinary child cannot rename or remove files, then exercise both operations with a grant and reject a conflicting rename. Reject a range write without a grant and a write past EOF. Overwrite bytes across a 512-byte file offset and append at EOF. Exit the shell and halt the first guest. | 59 |
| Storage read, 128 MiB | Attach the same data disk to a new QEMU process with fresh firmware variables. Read the latest note and the file whose three lines exceed the old 64-byte limit. Read back the replacement and renamed file, and check that the old name and deleted entries stay absent and verify that a shell child can read the file after reboot through the read-only gate. Check all five saved names and their exact byte lengths through a child’s directory listing. Stream a 1202-byte file written and patched by an application and read across the final short range. Verify EOF, a very large offset, an empty buffer and the per-call chunk limit. Reject a missing file and a short buffer, and verify that the old shell-only storage operations are still denied to children. Exit the shell and halt. | 59 |
| Storage migration, 128 MiB | Seed a disk with a known NOVA-FS2 snapshot. Read it and publish two successive NOVA-FS4 catalogs and payloads. Verify the newest text before shutdown. | 59 |
| Storage recovery, 128 MiB | Clear the newest FS4 payload sector while leaving its catalog intact. A fresh guest must read the previous migrated snapshot. | 59 |
| Application storage writer, 128 MiB | Boot the serial console test image with two supplied ELFs. Launch the writer with a grant, fill the file to 4096 bytes, reject a byte beyond that limit, and publish a three-byte patch across a sector boundary. | 59 |
| Application storage reboot, 128 MiB | Attach the same disk and start standalone cat without a write grant. The boot image includes cat from a validated native package. Compare its full 4096-byte output against the version with the patch. | 59 |
| Application storage recovery, 128 MiB | Damage a payload sector of the newest snapshot without touching its catalog. Restart and confirm that standalone cat returns the exact earlier 4096-byte version. | 59 |
| QEMU window console, 128 MiB | Use monitor keyboard events to type and edit `version` with Shift, Backspace and Enter. Capture a screenshot and verify the response pixels. Generate enough output to scroll, verify Page Up reveals the earlier response, and compare the live screen before and after Page Down, End and typing. Enter the user shell, run `ls`, return to the boot console and halt using the keyboard. | 59 |
| Binary storage, 128 MiB | Grow a legacy 1 MiB image during host binary import. Store a maximum-size binary and an updated version, and verify the newest length and checksum through the boot console. | 59 |
| Binary recovery, 128 MiB | Damage a sector of the newest binary payload. Reboot, verify the previous maximum-size binary, and load the original note from the same disk. | 59 |
| Disk application launch, 128 MiB | Start without echo in the RAM catalog. Reject missing and malformed binaries, launch a package and a raw ELF with arguments, then recover from a disk child fault and verify that its code and private pages are scrubbed and reused. | 59 |
| Zero-filled image data, 128 MiB | Store `bss.elf`, a program with 4 MiB of BSS, on a fresh data disk and launch it with `run-disk`. Every one of its 1024 zero-filled pages must read zero and hold the value written to it, and the task must return 1039 frames: 14 listed, 1024 zero-filled pages and the leaf that holds only them ([Milestone 107](milestones/107-image-quotas.md)). `cargo xtask test-zero-filled` runs it alone. | 59 |
| Local package install, 128 MiB | Build a signed repository, reproduce the index, and reject an incorrect public key and changed signature, index or payload before touching the disk. Stage an authenticated package under a different filename from its manifest name. Reject malformed or duplicate packages. List the installed name and version, and verify that host import cannot replace its registered source. | 59 |
| Local package reboot, 128 MiB | Reboot and run the installed package by name with arguments. Remove the package and verify its registration is absent. | 59 |
| Local package removal, 128 MiB | Reboot after removal and verify the registry is empty. Run directly from the staged package to show that its source remains available. | 59 |
| Local package update, 128 MiB | Reject missing registrations, malformed packages, equal versions and downgrades. Publish a newer package and verify that neither its current nor its recoverable source can be overwritten by the host importer. | 59 |
| Updated package reboot, 128 MiB | Reboot and list the new version. Launch it by the registered name and verify it runs different executable code from the previous version. | 59 |
| Package update recovery, 128 MiB | Damage the newer registry sector. Reboot, list the previous version and verify the previous executable still runs. | 59 |
| Local package dependencies, 128 MiB | Reject a missing or outdated requirement, update the provider, install the dependent package, and reject both a cycle and removal of the provider. | 59 |
| Package dependency reboot, 128 MiB | Verify both records survive reboot and the dependent application runs. Remove the dependent, then remove its provider. | 59 |
| DHCP and IPv4, 128 MiB | Use a restricted QEMU backend on `192.0.2.0/27`. Run `net ipv4` twice. Each invocation must obtain `192.0.2.9/27` and receive an ICMP echo from `192.0.2.2`. | 59 |
| Application UDP, 128 MiB | Configure a local peer and exchange bytes with a host loopback UDP socket. Verify denial before and after the granted launch, rejection of a broadcast peer and configuration retained after shell exit. | 59 |
| Routed UDP and DNS, 128 MiB | Learn the gateway and an off-link DNS server over DHCP from an isolated Ethernet fixture. Resolve a name and exchange bytes with an off-link UDP peer through that gateway. The fixture requires the gateway MAC on both IPv4 exchanges. | 59 |
| Application TCP, 128 MiB | Exchange bytes with a host-loopback TCP listener. The host reads through guest FIN, writes a split reply and sends FIN. Verify the complete reply, rejection on a closed port and denial with a UDP grant or after the TCP child exits. | 59 |
| Application TCP stream, 128 MiB | Verify release of a live connection on user fault and ordinary exit. Open another stream and check all 4096 request bytes at the host and the checksum of an 8192-byte response in NovaOS. | 59 |
| Verified HTTPS, 128 MiB | Generate independent P-256 roots with OpenSSL and serve a 7000-byte body over TLS 1.3 on loopback. The guest checks the body digest with the trusted root and rejects a hostname mismatch and a server signed by the other root. | 59 |
| Guest signed repository, 128 MiB | Serve a timed index and native package over trusted TLS. Deny staging under a TCP-only grant, reject a corrupted signature, expired index, wrong package length and altered package, then stage, install and run the valid package. | 59 |
| Guest repository reboot, 128 MiB | Boot with the same data disk and run the installed package. | 59 |
| Guest repository dependencies, 128 MiB | Reject a missing dependency, a cycle and a modified transitive dependency while keeping the previous registry. Install a signed application and its helper, upgrade the transitive requirement to the highest eligible version, and repeat the request. | 59 |
| Repository dependency reboot, 128 MiB | Boot with the same data disk and launch the application with its dependencies registered. | 59 |
| Ordinary boot without VGA, 128 MiB | Boot with QEMU `-vga none`, observe `Framebuffer: unavailable` over COM1, and verify the usual four tasks, service replies and halted CPU state. The monitor quits the emulator. | 0 |

The host repository batch test interrupts every source or registry write and retries the same set. It checks that the previous registry remains readable after each failure and that a completed update retains the old source for recovery.

The host VFS tests exercise path rules, rights, cursor and buffer behavior, per-task quotas and stale handles. The frozen Milestone 066 fixture is read through the legacy volume with a read-only test device. It records both current and previous snapshots and tests fallback after corruption. See the [Milestone 067 acceptance record](milestones/067-boot-vfs.md).

The volume format version 2 tests in `tests/tests/volume_v2.rs` cover a random model of operations, a device filled with files and emptied, a sparse 64 TiB volume, migration from version 1, damage, and an interruption at every block write of a workload, whole and torn, each of which must leave the state before or after the failing step and a clean full check. The `nova-abi` and `nova-tests` packages are optimized in the dev profile so that these tests take seconds. See the [Milestone 126 acceptance record](milestones/126-volume-format-v2.md).

Run `cargo xtask test-volume-v2`, which `cargo xtask test` runs after the data VFS guests. A guest writes a file to a version-1 volume, which `vfs-migrate` copies into a 64 MiB version-2 volume. Guests then mount it over Virtio-blk and ATA, create 100 files in one directory and a 600 KiB file, and read them back after a reboot. The host checks the whole volume, destroys its newest superblock, and a last guest must find the previous generation. `cargo xtask test-package-reclamation` runs on both formats. See the [Milestone 127 acceptance record](milestones/127-volume-v2-mount.md).

Run `cargo xtask test-namespaces`, which `cargo xtask test` runs after `test-volume-v2`. The domain supervisor's `run namespaces` binds tenants A, B and A's subdomain A1 to directories of a version-2 volume and refuses 10 bindings. Each tenant's task checks what it sees and is refused 7 ways out of its namespace, a task of A1 cannot remove a file that another holds open, and a tenant without a namespace is refused every path. The host checks every record's owner and adds the system's records to A's namespace. A second boot over ATA binds the same directories, and A finds the system's records read-only. A version-1 volume refuses the first binding. See the [Milestone 128 acceptance record](milestones/128-tenant-namespaces.md).

For [resource accounting](adr/0132-resource-accounting.md), run the same boundary probes with and without overflow checks. The sibling and volume tests compare updates with independent 128-bit sums. The recovery test reconstructs a checksummed volume with an impossible reservation and checks that the rejected change preserves both superblock slots.

```sh
cargo test --locked -p nova-tests --test domains --test volume_v2 accounting_
cargo test --locked --release -p nova-tests --test domains --test volume_v2 accounting_
```

Run `cargo xtask test-disk-quotas`, which `cargo xtask test` runs after `test-namespaces`. On a 2 MiB version-2 volume, the domain supervisor's `run disk` binds three tenants, refuses 9 quota settings (including a maximal block guarantee after the victim reserves space), guarantees the victim 64 blocks and limits another tenant to 64 blocks and 4 records. The capped tenant stops at both limits, the filler writes until the volume is full, and the victim's subdomain then writes 64 blocks. The host checks the volume and each owner's quota record. See the [Milestone 129 acceptance record](milestones/129-disk-quotas.md).

Run `cargo xtask test-disk-io`, which `cargo xtask test` runs after `test-disk-quotas`. On one CPU, the domain supervisor's `run io` runs the writers of each phase in one window of 800 ms: the victim and the adversary's four writers alone, then together with 70% of the CPU guaranteed to the adversary. It then sets the device's capacity to three quarters of the adversary's rate, guarantees the victim half of it, rejects maximal sibling guarantees in both units and runs both again, and runs a tenant limited to an eighth of the capacity. The host checks that the victim fell below its guarantee without settings and reached it with them, that the request peak stayed within its limit, and that calls waited for a period. The sector check permits an overshoot of twice the rounded-up ratio of sector capacity to request capacity. This tolerance cannot establish a hard sector cap. See the [Milestone 130 acceptance record](milestones/130-disk-io.md).

Run `cargo xtask test-manager`, which `cargo xtask test` runs after `test-disk-io`. The host installs the workload package on an 8 MiB version-2 volume and boots the domains image three times on it:
1. The resource manager creates two tenants, checks refused multi-field updates against live frame quotas, changes a setting and reports usage.
2. It restores both tenants, reads back both weight endpoints, checks capacity rollback by testing sibling admission and destroys one.
3. Before the last boot, the host leaves only the configuration's replacement file. The manager then starts the remaining tenant from it and gives a new tenant an unused owner.

Two additional boots use a copy with only the replacement, two invalid weight lines, a leftover pending namespace and a blocked staging path. After failed create, set and capacity commands the host kills the first guest, reopens the volume and repeats the checks on restart. Both runs must preserve the configuration bytes and leave no extra tenant records.

The first boot repeatedly refuses a pending workload with an impossible disk reservation. The host requires a package admission on each attempt, no workload start, no leftover owner quota and an exact configuration byte match. The second boot reads the live frame policy again.

Run `cargo test --locked --test domains --test volume_v2 manager_` and repeat with `--release`. The tests cover refused admission, failed publication, short writes, zero progress, full media and consecutive failed writes starting with only a replacement. Each interrupted volume is reopened and checked for a complete generation, matching directory and matching owner limits. These tests use an in-memory v2 block store. The QEMU staging error uses a nonempty directory.

Three further boots use a separate copy with 55 nested directories and a foreign file at the 128-byte path limit. Two forced stops leave the same cleanup marker. The host checks the six original bytes and moves the file into the system root. The third boot finishes removal while web reaches its fourth start. The primary volume exercises three create/destroy cycles and explicit reconciliation of a historical reservation. The host reopens the volumes to compare owner quotas, total reservations and available blocks.

Run `cargo test --locked --test volume_v2 cleanup_` and repeat with `--release` for busy handles, mixed owners, empty roots, chunk limits, reopening after every step and torn final writes.

The host checks the configuration, the owners and quota records of the tenants' records, the remaining workload's start count of 3 and the volume's consistency. See the [Milestone 131 acceptance record](milestones/131-resource-manager.md).

Run `cargo xtask test-vfs-data` for six 128 MiB VFS guests. The writable Virtio guest covers an ungranted mutation, protected system paths, a cross-mount move and a nested binary file. Reboot verifies the exact bytes over Virtio and ATA. Damage to the newest catalog boots into the previous path and contents. Two further guests check an injected Virtio flush failure with retry and a read-only image. Each guest exits 59 after `halt`. See the [Milestone 069 acceptance record](milestones/069-virtio-block.md).

Run `cargo xtask test-gpt` for four 128 MiB GPT guests. Verify Virtio writes and reboot, recovery from a corrupt primary header over ATA, and refusal of overlapping partitions with valid CRCs. The harness compares bytes outside the mounted extent and checks that the rejected disk stays byte for byte intact. Each guest exits 59 after `halt`. See the [Milestone 070 acceptance record](milestones/070-gpt-data-partition.md).

Run `cargo xtask test-block-cache` for a 128 MiB Virtio GPT guest. Read a registry file in two shell sessions, observe the same size, and verify that the second read increases cache hits without adding misses. The read scenario leaves the backing image byte for byte intact. The guest exits 59 after `halt`. The Virtio flush-failure test also checks that the cache counts the error and the operation can be retried. See the [Milestone 071 acceptance record](milestones/071-block-cache.md).

Run `cargo xtask test-package-reclamation` for two 128 MiB Virtio guests. Install and update through three versions and verify the exact inode and sector capacity reclaimed from the oldest source. Reboot, check the retained source and a staged executable, and launch the current version. Both guests exit 59 after `halt`. The host suite also injects failures across the shared catalog commit. See the [Milestone 072 acceptance record](milestones/072-package-source-reclamation.md).

Run `cargo xtask test-cpu-topology` for 128 MiB guests with one, four, and eight vCPUs and a four-vCPU guest whose test kernel omits the Limine RSDP request. Compare each boot inventory with the `cpus` command, verify the APs' distinct stacks and guard fault results, xAPIC mode and the missing SRAT, then check the two wake and timer acknowledgements per AP. Run the ordinary task demo from the console. Each guest exits 59 after `halt`. See the [Milestone 075 acceptance record](milestones/075-apic-interrupts.md).

The same command exercises shared page invalidation with four and eight vCPUs. It also boots a timeout image that withholds the final invalidation from one AP and checks that both frames stay reserved before the task demo runs. See the [Milestone 076 acceptance record](milestones/076-shared-tlb.md).

After a successful shared shootdown, the four- and eight-vCPU guests ask one AP to load a disposable task root. The BSP observes the AP's CR3 and residency bit, rejects retirement while the root is loaded, then retires the root and recovers all six private frames after the AP switches back. The one-vCPU, missing-RSDP, and injected shootdown timeout guests skip the residency probe. The host SMP tests cover all 64 CPU slots, simultaneous pins from two threads, and exclusion between residency, page-table edits, and retirement. See the [Milestone 077 acceptance record](milestones/077-address-space-residency.md).

The four- and eight-vCPU guests also verify the transfer of execution ownership from the BSP to an AP and back. The AP is refused while the BSP holds ownership on the bootstrap root. The BSP is refused while the AP holds ownership. The host tests race two CPU claims and exercise temporary unpinning and heap edits. See the [Milestone 079 acceptance record](milestones/079-scheduler-ownership.md).

The same guests then run a disposable ring-three task on the APs. AP 1 returns it at a system call, AP 2 preempts it with its local timer after the task zeroes the GS base, and AP 1 resumes it to its exit call. The BSP checks the saved registers and XMM state between slices. Resumed once more, the task reads a supervisor page, and AP 1 reports the user #PF and keeps serving commands. The BSP then reclaims the task's six frames. The other three guests skip this probe. See the [Milestone 080 acceptance record](milestones/080-ap-user-dispatch.md).

Next, the same guests queue one task per CPU slot, up to eight, on the first AP's run queue. Idle APs wake and steal tasks from it, run at least four slices of each task and requeue it on their own queue after each timer preemption. The BSP checks every task's exit state, its slices and the CPUs that ran it, requires at least one steal and two APs and reclaims all frames. The host tests check the per-CPU queues under eight CPUs that take, requeue and steal 512 tasks, removal racing with stealing, and a consumer that halts only through the idle set while 50,000 tasks arrive. See the [Milestone 081 acceptance record](milestones/081-cross-cpu-run-queue.md).

The same guests then queue one system-call task per CPU slot, up to eight. Each task yields three times, writes `hello` and its identifier byte by byte, writes one invalid byte and is denied a spawn. The APs serve the yields and denials. The BSP serves every console write and prints each task's line whole. The xtask harness requires one `AP task N console: hello N` line per task and the exact totals of yields, denials, writes and rejections. The host tests check the call classification, the console byte rule and line assembly. See the [Milestone 082 acceptance record](milestones/082-ap-system-calls.md).

Last, the same guests queue an even number of IPC tasks, up to eight, as client and echo pairs. Each client sends 1 to 16 and waits for each word back incremented; each echo task waits for the words, returns them and sees Closed when its client exits. The APs serve every call and park and wake the waiting receivers. The xtask harness requires the exact message, Closed and frame totals, at least one park and as many wakes as parks. The host tests check delivery to a parking and a parked receiver, Closed on exit, Denied handles and 64 pairs exchanging 200 rounds on four threads. See the [Milestone 110 acceptance record](milestones/110-ap-ipc.md).

In probe builds with a ready AP, each program also starts a runtime observer on one idle AP. It prints that it observes the program and then checks the runtime's scheduling invariants under the kernel lock until the program ends. The BSP then prints the snapshots and the lock's acquisitions and waits. After the task demo on 4, 8, 16 and 256 vCPUs, the harness requires the observer's start line whole and once and a report without a failure. `cargo xtask test-tenants` adds a four-vCPU guest that runs the 64 tenants under observation and requires at least 65 live tasks seen at once. The host tests check mutual exclusion of four threads, the holder and counts, and the panic on re-entry. See the [Milestone 111 acceptance record](milestones/111-kernel-lock.md).

`cargo xtask test-domains` also boots a four-vCPU guest and runs the whole domain supervisor scenario while idle APs run its children's slices. Two compute tasks must match their precomputed checksum. The harness requires the loan report with consistent totals and at least one slice preempted on an AP, and the runtime observer's report. The four-vCPU tenant guest requires the loan report too. See the [Milestone 112 acceptance record](milestones/112-ap-task-loans.md). Both four-vCPU guests also require calls served on APs: the domain supervisor's relay task answers 8 requests through its tenant's mailboxes with every send and receive in order, and in the tenant guest the APs must serve more calls than they restart on the BSP ([Milestone 113](milestones/113-ap-served-calls.md)). Since [Milestone 114](milestones/114-mailbox-waits.md) the relay and the supervisor wait for values instead of polling. The domain harness requires, in order, the relay's last wait, a supervisor wait that ends empty because every other task waits, and the destroy that ends the relay's wait. The tenant guest requires slices that ended at a mailbox wait served on an AP. Since [Milestone 115](milestones/115-bsp-idle.md) the four-vCPU domain guest also requires that the BSP idled beside lent tasks and that APs served mailbox waits. Since [Milestone 116](milestones/116-halting-idle.md) it requires APs to have woken the halted BSP more often than the PIT did. Since [Milestone 117](milestones/117-ap-heap-calls.md) the four-vCPU tenant guest requires heap changes served on APs. Since [Milestone 118](milestones/118-per-cpu-placement.md) both four-vCPU guests check the task placement line, and require APs to take tasks from their own run queues; the tenant guest also requires them to take more from their own queues than they steal. Since [Milestone 119](milestones/119-ap-object-calls.md) the tenant hoarder creates and destroys 64 mailboxes first, and the four-vCPU tenant guest requires object calls served on APs, at least 64 object pages unmapped on APs and BSP flushes no more numerous than those unmaps. Since [Milestone 120](milestones/120-ap-exits.md) the four-vCPU domain guest requires children that exited on their APs, counted in the loan report's slice endings. Since [Milestone 121](milestones/121-cpu-time-accounting.md) the domain and tenant harnesses check the kernel's CPU time report: no CPU charged beyond the elapsed time, CPUs, retired tasks and domains holding the same time, and a fresh 10 ms PIT window measured within 9 to 11 ms; the four-vCPU guests must charge time on an AP. The domain guests also require that two runs of the same compute task were charged within 3× of each other, that the root kept them after their tenant went, and that a live busy task showed time. Since [Milestone 122](milestones/122-cpu-limits.md) they also run two fixed-work tasks below a tenant limited to 20 ms per 100 ms while the supervisor waits, and require that the tenant's CPU time stayed within its limit plus a tick or slice per task in each period, that the work needed at least three periods' limits, and that the kernel throttled tasks.

Run `cargo xtask test-cpu-scale` for the ceiling of ADR 0098 on QEMU, which `cargo xtask test` also runs after the topology guests. A 256 MiB guest has 256 vCPUs with `-cpu qemu64,x2apic=on` in two NUMA nodes of 128 CPUs and 128 MiB, with SLIT distance 21. The harness checks the full inventory and the NUMA lines in the boot log and in `cpus`, 255 parked APs, x2APIC mode, interrupts and the shared shootdown on every AP, and the residency, dispatch, run-queue, system-call and IPC probes, then runs the task demo. A 128 MiB guest with 16 x2APIC vCPUs and no SRAT follows. The host tests check 256-processor inventories, SRAT and SLIT parsing and its failures, and the 256-slot CPU sets. See the [Milestone 108 acceptance record](milestones/108-cpu-topology-scale.md).

After the task demo, the one-, four- and eight-vCPU guests also run `buffers`. The supervisor grants one shared buffer to five workers in turn. The harness requires the read-write answer, a write fault for the read-only grant, read faults after revocation and destruction, a scrubbed buffer created from the same frames and the revocation of the last grant when the supervisor exits. The host tests check rights, sizes, the shared window and its placement after the heap. See the [Milestone 083 acceptance record](milestones/083-revocable-shared-buffers.md).

Run `cargo xtask test-desktop` for the user-space desktop guest, which `cargo xtask test` also runs after the keyboard guest. Its console image carries `desktop.elf` and `notes.elf`. The harness drives QEMU's PS/2 mouse and keyboard through the monitor. It moves and clicks at the boot prompt and opens the shell with the keyboard. It requires `run desktop.elf` to be denied the display, then starts `run-desktop desktop.elf` and requires the attach at 0x8000000000. It drags the second window by its title bar across the first, types into it, presses the first window's uncovered body and closes the desktop with Escape. The serial reports must name the expected press positions, the moved corner and the typed text, and nothing else, followed by the display release. Screen captures must show the dragged title bar, the repainted vacated area, the swapped focus colors, the raised window and the restored console. The harness then types `run desktop` at the boot prompt. The server must create and grant two surfaces to a test client from its own image and to `notes.elf` from catalog entry 3, and report their first frames. Keys typed into the focused second window must arrive only at its client. A drag across the first client's surface and off its right edge must report the press, a release clamped to the edge and its move count, and a capture must show the stroke the client drew with squares on the press and release. A `!` sent to the first client must fault it and release its grant while the server keeps running and the second client still receives keys. After the press, `x`, Enter, `o` and `k` must put `x` on the first notes line and `ok` on the second. Captures must show both client surfaces with their own colors, labels and text, a focus bar only on the focused client and, after a press on the second surface, the mark at the routed pixel. Only the explicit presses on surfaces may reach a client, each grab must end with its release, and no event may be dropped. Escape must end with the display release, the destruction of both buffers and `Desktop closed.`. In both phases, the paint summary must report as many framebuffer writes as damaged pixels. The image's desktop faults on a grave accent: three faults must give two restarts and then `Desktop faulted and could not restart.`, with the display, both buffers and both clients released after each, and a new `run desktop` must restart again and close normally. The host tests cover packet decoding, the desktop model, event and layout encoding, the surface protocol, its version check and event encoding, the mapping of screen points to surface pixels and the shared renderer, which must paint only the damaged rectangle and clip each surface to its window body. Off-screen composition must match direct rendering and write each damaged pixel once. Moves and releases must round-trip through event words, a surface grab must report each new pixel clamped to the surface, and a stroke must join its moves with lines. The notes model checks bounded insertion and deletion at the caret, full lines, Enter and Backspace navigation. See the [Milestone 084](milestones/084-pointer-desktop-prototype.md), [Milestone 085](milestones/085-user-space-desktop.md), [Milestone 086](milestones/086-client-surfaces.md), [Milestone 087](milestones/087-client-events.md), [Milestone 088](milestones/088-off-screen-composition.md), [Milestone 090](milestones/090-desktop-restart.md), [Milestone 091](milestones/091-window-applications.md) and [Milestone 092](milestones/092-surface-drags.md) acceptance records.

The [window resize acceptance](milestones/gui-window-resize.md) extends that guest. A launch of `notes.elf` from the plain shell must exit with status 3 and return to the prompt. In the desktop, the monitor drags the notes window's lower-right grip from 480×300 to 72×50 and back at the tested 1280×800 mode. The captures check clipping, repainting, the grip and the previously typed note. The two grip presses leave the surface event count unchanged.

The [pointer hover acceptance](milestones/gui-pointer-hover.md) moves the pointer across both notes rows without a button press, then onto the title bar. Captures require the highlight to follow the row and vanish when the pointer leaves. Host tests check occlusion, preserved keyboard focus, grab precedence, protocol version 3 and the hover queue's idle-only admission.

The [notes editing acceptance](milestones/gui-notes-editing.md) clicks the second row between `o` and `k`, types `x`, then presses Backspace. The captures check the caret and require `ok` to become `oxk` and then `ok` again.

The [notes keyboard acceptance](milestones/gui-notes-keyboard.md) drives arrows, Home, End and Delete through the PS/2 device. The keyboard guest uses both Backspace and Delete to edit the boot-console command and keeps the End scrollback check. The desktop guest edits both notes rows without a click and checks the resulting text and caret in a capture.

The [text editor acceptance](milestones/gui-text-editor.md) extends `cargo xtask test-files`. The guest opens the new empty file, presses Edit, types two lines and checks the text, the caret and the footer. Close with unsaved changes must show the guard, Save must report `Saved`, and the preview must show both lines. After the reboot the harness reads the saved bytes from the volume and requires that no `.saving` sibling remains. The [delete acceptance](milestones/gui-files-delete.md) then removes `old.txt` after a confirming second press and refuses to delete the non-empty folder `keep`. The volume check requires that `work/old.txt` is gone and that `work/keep/inner.txt` remains.

The [clipboard acceptance](milestones/gui-clipboard.md) extends `cargo xtask test-files` and `cargo xtask test-desktop`. In the editor the guest selects all, copies, pastes on a new line, cuts the last word with Shift+Home and Ctrl+X and selects a line break with Shift+Left; the server must log 11-byte and 5-byte copies and an 11-byte paste, a capture checks the rows, the footer and the selection colour, and the saved file must read `hello\nworld\nhello\n`. In the Terminal the guest drags over `clip me`, copies with Ctrl+C and pastes with Shift+Insert after `echo `; the server must log a 7-byte copy and paste, and captures check the selection and the repeated output.

The [undo and wheel acceptance](milestones/gui-undo-wheel.md) extends both scenarios again. After the clipboard steps the editor guest presses Ctrl+Z and Ctrl+Shift+Z; captures must show the cut word back with the caret after it, then gone again with the caret at the start of the empty last line, and the saved file is unchanged. After the Terminal flood the guest turns the wheel one notch away from the user and back with QEMU's `mouse_move 0 0 1` and `mouse_move 0 0 -1`; the server must log both wheel events for window 3, the first five output rows must reappear three rows lower, and the second capture must match the first.

The [Terminal history acceptance](milestones/gui-terminal-history.md) extends `cargo xtask test-desktop`. After the Terminal window closes, the guest opens a new one from the launcher; the kernel must log a nonzero `Terminal history: load`, and after Up a capture must show the last command of the closed window. In Notes the guest selects with Shift+End, cuts with Ctrl+X and pastes with Ctrl+V; the server must log a 1-byte copy and paste, and captures check the selection colour and the restored row.

The [desktop session acceptance](milestones/gui-desktop-session.md) runs in the regular `cargo xtask test-desktop-sdk` guest. After `run desktop` the server must report the UTC clock without opening a window or spawning a client. A capture must show the taskbar without task buttons and the reported time, or the next minute, in the clock area. The guest then opens Notes from the keyboard launcher as window 1 and runs the SDK package as window 2. The probe image keeps the prototype layout for the scenarios above. Since the [session exit acceptance](milestones/gui-session-exit.md), Escape typed into Notes must leave Desktop running, Files must return from a preview of `/data/system/registry` to its folder on Escape, and the guest leaves through Apps > Exit to Console. The [desktop boot acceptance](milestones/gui-desktop-boot.md) adds `cargo xtask test-desktop-boot`, which `test-desktop` runs before the SDK guest. It boots `serial-console-desktop-boot.img`, types nothing until the session clock is reported, requires that no `nova>` prompt or window appeared first, and then leaves through Apps > Exit to Console back to the prompt.

Run `cargo xtask test-tenants` for the scale guest, which `cargo xtask test` runs after the resource-domain guest. It runs `run tenants` twice in one boot on the same image. The supervisor must report a tree of 1021 tasks and 512 mailboxes and create 64 tenants, each guaranteed 16 frames, 1 task and 3 mailboxes, each running an echo task with a request and a reply mailbox. Every tenant must answer its request, be charged 14 frames, 1 task, 2 mailboxes and 2 grants, and the root its own frames plus 15 for each tenant. An adversary must create exactly 320 mailboxes before busy (3) and then create a subdomain to signal its report ([Milestone 123](milestones/123-cpu-guarantees.md)), every tenant must then get its third, and teardown must cancel 65 tasks, destroy 512 mailboxes and return the root to its starting frames ([Milestone 105](milestones/105-tenant-scale-scenario.md)). Then a tenant with a frame guarantee and limit of 1024 must grow its heap a page at a time to 1009 pages and 3 tables, filling its limit, before over limit (39), then trade a page for a subdomain to signal its report, and teardown must return its 1025 frames ([Milestone 106](milestones/106-heap-quotas.md)). A four-vCPU guest then runs `run tenants` once more while an AP observes the runtime under the kernel lock ([Milestone 111](milestones/111-kernel-lock.md)).

Run `cargo xtask test-cpu-isolation` for the CPU isolation guests, which `cargo xtask test` runs after the scale guest. It boots guests with 1, 4 and 16 vCPUs and runs `run cpu` once in each. The supervisor guarantees a victim tenant 50 ms per 100 ms, starts four spinning tasks per CPU in an adversary tenant without a guarantee and waits for one fixed-work task of the victim. The victim's CPU time must reach its guarantee in every full period of the window, counting a period as 110 ms and leaving out two for the window's ends. The adversary must have kept the other CPUs at least half busy, and on 1 vCPU the kernel must report entitled tasks moved ahead at a period's start ([Milestone 123](milestones/123-cpu-guarantees.md)). With more vCPUs, other CPUs take the victim's tasks before a period starts. On 16 vCPUs the harness requires only three quarters of the guarantee, since 16 vCPUs on the 11-core test host spend most kernel lock acquisitions waiting. A weights phase then runs a light tenant of weight 100 spinning two tasks per CPU beside a heavy tenant of weight 300 with one fixed-work task per CPU in a subdomain. On 1 and 4 vCPUs the heavy tenant must get at least two thirds of their time, and on 16 vCPUs the share is reported ([Milestone 124](milestones/124-cpu-weights.md)). The 4- and 16-vCPU guests have two hardware threads per core. A set phase then spins a crowd tenant on every AP and dedicates a quarter of the cores to an owner tenant, which runs one fixed-work task per core. The set must hold every thread of its cores off the BSP's, given, released and given again; the kernel's counts must show the owner's tasks starting on the set, no other domain's task starting there and no owner task on a shared AP; and each owner task must run at least half the window. On 1 vCPU the set must be refused ([Milestone 125](milestones/125-exclusive-cpu-sets.md)).

Run `cargo xtask test-domains` for the resource-domain guest, which `cargo xtask test` also runs after the desktop guest. Its console image carries `domains.elf`, and the harness runs `run domains` twice in one boot. The supervisor must find the system domain and itself under the root, create two tenants and a subdomain, and start a task in the subdomain and one in the second tenant. Destroying the first tenant must cancel its task, reclaim and scrub its frames and remove both domains, and its capabilities must then be stale. The second tenant's task must be confined to its member capability and create domains only below its own. A third tenant's task must reuse the reclaimed frames, the root must not be destroyable, and only the system domain may remain. Both runs must print the same ids and complete. Since Milestone 095 the supervisor also reads frame counts: the root must hold its own frames at the start and end, tenant A must hold its task's frames and its teardown report the same number, tenant C must grow by the three heap pages its task adds, and a two-page buffer must raise the root by two frames. The harness checks the reported numbers against the reclaim and buffer reports, and the kernel asserts at every query and teardown that the counters match the frames held. Since Milestone 096 a final phase checks memory guarantees in the 48-frame tree: invalid, overcommitted and root settings must be refused, an adversary without a guarantee must run out of memory after 8 heap pages with 18 frames, a buffer and a second adversary task must be refused, and the victim must grow to its 20-frame guarantee before meeting its limit. Teardown must return both guarantees. Tenant B must be unable to guarantee its subdomain a frame or configure its own domain. The host tests cover carving, the reserve at every depth, limits and the return of guarantees. Since Milestone 097 a further phase checks task slots and domain table entries: the root must hold 3 tasks and 6 domains, the victim is guaranteed 1 task and 2 domains, an adversary's task must be refused after 2 subdomains while entries stay free, a second adversary task must be refused while a slot is free, a grant must be charged to its grantee, the victim must create its 2 subdomains and start its task before meeting its domain and grant limits, and teardown must return every entry. The host tests cover the resource encoding, a guaranteed table entry and a full tree. Since Milestone 099 every created domain's record costs its parent a frame: tenant A must hold 11 frames, a guarantee of 17 is refused with 16 left, and the adversary grows 6 heap pages with 16 frames. The object phase runs in a pool limited to 6 domains, where the adversary must stop after 2 subdomains with more than 1000 table entries free. A scale phase must fill the 48-frame tree with 38 domains below one tenant in 37 record frames, release their capabilities and return them all at teardown, and a depth phase must refuse a ninth level below the root. The host tests cover the 1024-domain ceiling, the depth limit, a limited parent that keeps its children's guarantees and a random comparison of the incremental reserve with one counted from scratch. Since Milestone 100 every supervised task's capability table costs its domain a frame: the root holds 11 frames, tenant A 12 and tenant C 14, a guarantee of 16 is refused with 15 left, and the adversary grows 4 heap pages. Tenant B must create five subdomains in capability slots 1 to 5, the scale phase must hold 37 domains in 36 record frames while the supervisor keeps 38 capabilities, the last in slot 37, and a released slot must refuse a second release. A host test fills and reuses a 256-slot table. Since Milestone 101 the `buffers` supervisor fills its 16-page window with three four-page buffers where it once met a full table of two, and each buffer's record costs its creator a frame: the two-page buffer raises the root from 11 to 14 frames, and the supervisor must hold seven buffers at once in 26 frames and return to 14 when six are destroyed. Since Milestone 103 each supervised child's task record costs its domain a frame: tenant A holds 13 frames and tenant C 15, and the adversary grows 3 heap pages. Since [Milestone 106](milestones/106-heap-quotas.md) heap tables count as well: tenant C grows to 17 frames with its heap's directory and leaf, the adversary grows 1 heap page, and the victim grows its heap a page at a time to its guarantee. The tree holds 1021 tasks, so the object phase's pool is limited to 2 tasks, and the adversary's second task is refused while the victim's guaranteed task is free. A crowd phase runs 3 children of 12 frames each in one tenant at once, more than the former two child slots, until the next one no longer fits in the 48-frame tree, and teardown cancels them and returns their records. Since Milestone 104 a mail phase limits a tenant to 2 mailboxes and refuses a third. It grants a tenant task receive on one and send on the other, carries 41 and the answer 42 through them, refuses a second grant, a second send to a full mailbox and a send on a receive grant, and checks that teardown releases the grants, destroys both mailboxes and leaves their handles unknown. A guarantee phase limits a pool to 3 mailboxes, and the adversary's third is refused while the victim's guaranteed one stays free. `cargo test -p nova-tests --test objects` checks that domain records, task records, capability tables, buffer records and mailbox records take disjoint pages covering the 4096-page region and that the 512-slot filled set fills, empties and reuses its lowest empty slot. The host tests cover the tree, generations, the bounded table, per-task capabilities with rights and the ledger. See the [Milestone 094](milestones/094-resource-domains.md) [Milestone 095](milestones/095-memory-accounting.md), [Milestone 096](milestones/096-memory-guarantees-and-limits.md), [Milestone 097](milestones/097-kernel-object-limits.md), [Milestone 099](milestones/099-kernel-object-memory.md), [Milestone 100](milestones/100-capability-tables.md), [Milestone 101](milestones/101-buffer-records.md), [Milestone 103](milestones/103-task-records.md) and [Milestone 104](milestones/104-tenant-mailboxes.md) acceptance records.

Run `cargo xtask test-shell` for the console shell guest alone; `cargo xtask test` runs it with the other console guests. Since Milestone 089 it also runs `fault.elf lines`, which prints 64 lines of 69 characters with `writeln!` and then a piece of text with a rejected byte. Every line must arrive whole, and the kernel's wait, child and exit reports must start their own lines. No part of the rejected piece may appear, which fails deterministically if task text is printed byte by byte. See the [Milestone 089 acceptance record](milestones/089-whole-console-writes.md).

Run `cargo xtask test-vfs-packages` for three 128 MiB guests with the signed repository and the writable volume. Authentication rejection tests precede installation of five packages. Reboot verifies the registry and launches the root app. After damage to the newest package registry, the previous generation supplies the old dependency and both unrelated packages. The same signed request succeeds again. Each guest exits 59. Both suites run from `cargo xtask test`, along with the host tests for failure injection and legacy migration. See the [Milestone 068 acceptance record](milestones/068-writable-data-vfs.md).

The user-mode probes also require each retired task to return all its frames under the bootstrap root. The kernel allocates those exact frames again and reads all words before applying the normal first-map clear, then returns them to the pool. The permission probes must also reclaim the unstarted service.

The test guest uses isa-debug-exit values from `0x10` through `0x1d`, with `0x1c` unused. QEMU reports twice the value plus one. Each run has a 60-second deadline. The supervisor kills and reaps overdue guests and rejects unexpected exits or serial results. Inspect `target/genesis/*.serial` after failures. For the ordinary image, the QEMU monitor's `info registers` reports the final CR3, task register, kernel stack address, CPL 0, HLT and cleared IF.

Run `cargo xtask test-fpu-context` for the five synchronous dispatch, timer scheduling, and blocking IPC guests. The scheduler and blocking IPC probes preserve distinct floating-point values across switches. The fault-and-restart probe also checks that the replacement starts with clean state. See the [Milestone 078 acceptance record](milestones/078-fpu-context.md).

The scheduler, blocking IPC and two-pair tests use QEMU's instruction-driven virtual clock so the number of guest instructions between timer deadlines does not depend on host speed. The scheduler test requires at least five alternating IRQ0 switches and verifies the roots and interrupted user RIPs. The IPC tests verify the order of waits, wakes, cancellation and revocation. See the [QEMU invocation reference](https://www.qemu.org/docs/master/system/invocation.html).

GitHub Actions runs the same commands on an Ubuntu 24.04 x86_64 runner. For a local reproduction comparison, run `cargo xtask image` in two fresh checkouts with the same tool versions and compare SHA-256 of both ELFs and the raw image. The memory numbers can vary with firmware and kernel size, so tests check relationships and bounds.

Run `cargo xtask release` for production acceptance. It checks that the FAT volume contains the built ELFs, boots the ordinary image and checks both replies, all four task exits and the final halted CPU state. It keeps `target/genesis/release.serial`, `target/genesis/release.monitor` and `target/genesis/release-screen.ppm`. The QEMU screen capture must match the reported video dimensions and the expected pixels in the banner, title and console label. CI rebuilds the ZIP from a clean source archive, compares the bytes and uploads the checked bundle and logs. See the [first prototype acceptance guide](milestones/016-prototype.md).

For Milestone 002, an optimized native Rust 1.100.1 build on an Apple M3 Pro (macOS 27.2.1, arm64) timed allocation across 16 usable extents of 4096 frames each, separated by equally sized bootloader-reclaimable extents. The median of 31 complete passes was 2.69 ns per issued frame (range 2.68–3.55 ns). Timing excludes map construction and validation. The result includes the loop and optimizer barriers and measures native host code. In that build the allocator state was 48 bytes. The x86_64 kernel ELF contains 96 KiB of BSS for its copy of the descriptor array.

Package repository acceptance also uses curl, OpenSSL and Python 3 to serve a signed snapshot over loopback HTTPS. It checks rejection of untimed, expired and not-yet-valid network indexes before requesting a payload. It rejects an altered download before touching the data disk. The accepted download is installed, launched after reboot and then removed in QEMU.

## Isolation regressions

Run `cargo test --locked --release -p nova-tests --test domains --test volume_v2 --test data_vfs --test transmit` for capability rights, accounting, cleanup, logical history contents and the actual HAL transmit guard. The host transmit tests hold the lock across another thread's timeouts and split each line into 16 writes from four competing threads. A separate writer verifies the 512-byte panic diagnostic limit. The desktop test image's Terminal child requires denial on a raw history open and the dedicated load and save calls before serving its existing input and output tests.

Use `cargo test --locked --test domains sibling_admission_and_delivery_baseline -- --nocapture` for the pre-137 baseline. A single-sector call costs one request and one sector. Test one configured unit at a time. Charge child B once in the active case, issue 100 attempts from A, then the remaining 49 from B. In the idle case age B out of the activity window and issue only A's attempts. Count charged units independently of admission labels.

## Milestone 136 performance probes

Run `cargo xtask benchmark` alone on an idle host. This boots a dedicated image with 1, 4 and 16 vCPUs, verifies the paired windows and writes `target/genesis/benchmark.csv` on success. Check the exit status before using that file. Allow up to 300 seconds per VM. For the independent host series run `cargo test --locked --release --test domains admission_cost -- --ignored --nocapture`. Keep the MODEL rows and record the environment alongside the results. See [ADR 0136](adr/0136-kernel-timing.md).

## Manager release scale

Run `cargo xtask test-manager-scale` separately from timing-sensitive suites. Two 128 MiB QEMU boots use the same fresh 16 MiB V2 virtio disk. Create 64 tenants, reject a 65th, verify every running task and serialized setting on both boots, then remove 63 while sampling the survivor's CPU counter. Remove the survivor last. Reopen the volume after each boot, check the tree, configuration, directory owners, quotas and reservations. Both guests must exit 59.

## Storage interruption and cancellation

Run `cargo xtask test-storage-progress` with four emulated CPUs. The dedicated probe forces one missed completion after a 128 KiB unlink. Verify nonzero successful AP mailbox receives during the poll deadline and recovery create, two exits of 59, 32 blocks before recovery and zero afterwards. Check the reopened tree and a cancelled throttled task across domain reuse. Never use the fault image for persistent data. `cargo xtask test-disk-io` separately checks active siblings and strict peak limits.

## M139 local acceptance

Run `cargo xtask test-cpu-isolation` for the fixed-work and bidirectional
weight checks, `cargo xtask test-task-scale` for 1,280 simultaneous workers,
and `cargo xtask test-periods` for full-period delivery on the V2 disk and
on 1, 4 and 16 vCPUs. Run these sequentially on an otherwise idle host.
Archive the corresponding serial files under target/genesis. Each
`Periods` row gives count, longest duration in microseconds, minimum
subtree CPU microseconds, minimum device calls, minimum sectors and
minimum completed leaf write bytes. See [ADR 0141](adr/0141-period-delivery.md).

## M140–144 local acceptance

Use a quiet host and run these individually. Keep the serial files and
the matching image manifests from target/genesis. Record the revision,
firmware pair, QEMU version and host load separately.

| Command | Evidence |
| --- | --- |
| `cargo xtask test-periods` | Virtual-clock storage plus CPU service at 1/4/16 vCPUs. [ADR 0142](adr/0142-period-accounting.md) adds coverage and service fields to the M139 rows. The CPU parent and child rows must agree. |
| `cargo xtask test-disk-wall` | Single-CPU storage under ordinary QEMU time. Keep failures alongside virtual-clock results. Host scheduling affects this run, so run it outside shared CI. |
| `cargo xtask test-disk-reopen` | Write 400 KiB in 512, 4096 and 8192 byte transfers on a fresh V2 disk. A second boot verifies the pattern and EOF. The host reopens and compares content after each boot. |
| `cargo xtask test-task-scale` | One 256 MiB boot per topology at 1/4/16 CPUs. Check 16 buffer owners, 64 temporary exits, 1280 live workers, peak replies and teardown. |
| `cargo xtask test-idle-shell` | A 30-second serial wait and wakeup. Also part of test-shell. The full suite exercises keyboard input separately. |
| `cargo xtask test-server` | Two boots of server.img using the manager console and a disposable V2 volume. Expect host-requested exit 0 after each guest halt. |

The `server` profile uses the serial-console kernel with no probe features.
The isolated lifecycle test provisions its own workload package. A blank
volume started manually does not contain that package.

The M145 task-scale probe additionally grants one mailbox to all 1,024
workers and one read-only buffer to 64 workers. Require a failed first
overflow under a one-frame mailbox budget, unchanged charges, success
after expansion, duplicate refusal, 3,136 live grants, explicit drain to
2,048 and restoration of the initial memory totals after cancellation.

## M148–150 follow-up

- Run `cargo xtask test-idle-shell` for the probe-only boot wake counter,
  command dispatch, a 30-second shell wait, a file listing and return.
- Run `cargo xtask test-disk-reopen` for two overlapping tenants and two
  V2 boots. See [ADR 0149](adr/0149-mixed-reopen.md) for timing boundaries.
- Run `cargo xtask test-domains` to check live CPU accounting. The old
  four-CPU probe could issue 1,000 yields before observing a charge. A
  yield on the BSP does not establish that a remote CPU has released its
  claim. Require a positive sample before teardown within one 100 ms
  scheduling period of starting observation. The initial failure lacked
  an elapsed timestamp, so its actual wait is unknown.

## M152 — SMT fixture

In `cargo xtask test-cpu-isolation` the 4- and 16-vCPU cases use the
Nehalem model with two threads per core. The ordinary single-CPU model
is unchanged. QEMU 11.1.4 TCG warned about the default AMD model's SMT
description and explicitly rejected topoext. The separate test-periods
profile retains its existing CPU model and thresholds. Record both tests,
as the aggregate SMT scenario permits more slack than the period probe.

## M153 — Object table growth

Run `cargo xtask test-domains` for the small layout and
`cargo xtask test-task-scale` for 256 MiB on 1, 4 and 16 CPUs.
The latter supersedes M145's counts. Fill 2,046 created domains using
capability release and 1,024 mailboxes, test exhaustion, move the first
mailbox anchor, reject its stale handle, verify the last and replacement
handles, then release the tree. Exercise all 64 buffer window pages and
reuse the first. Run 20 workers per tenant, check 3,904 grants before
drain, 2,560 after drain and exact baseline recovery after 1,280
cancellations. The 1,024 buffer quota is not a claim of that many
simultaneous mappings in a single task.

## M157–158 — Shared buffer occupancy and runtime lock attribution

Run `cargo xtask test-tenants` with the ordinary domain probe to require
denial of buffer creation by the nonleader hoarder. Then run
`cargo xtask test-task-scale` with the dedicated [test-only kernel](adr/0157-buffer-scale.md).
Check 16 parked owners of 64 mappings, a refused 1,025th allocation from
an empty window, unchanged frame charges on refusal, all 16 cancellations
and zero remaining buffers. The supervisor then fills and reuses its own
window. The existing 1,280-worker phase must still restore the baseline.

On SMP the host also validates the [observer ticket split](adr/0158-observer-tickets.md)
against aggregate counts. Compare only runs with the same observer policy.
The ordinary image and server never enable the task-scale feature.

## M159 — Paired runtime measurements

See [local mailbox and recall results](milestones/176-local.md#mailbox-transfers-and-fifo-recall) for the 4 and 8 CPU comparison.

Run `cargo xtask profile-lock` from the workspace root. One diagnostic
image boots twice per topology (4 and 16 vCPUs, 256 MiB), first without
and then with AP observation. Each boot must pass the scale checks,
produce wait, hold and AP polling distributions and exit with 59 within
the guest deadline. Inspect `target/genesis/lock-profile.lock-*.serial`.
The suffix is the vCPU count and observer state. Keep raw distributions
and the image manifest together. See [ADR 0159](adr/0159-lock-profile.md)
for the measurement interval and limitations.

## M161 — Repeat CPU and storage delivery

Run `cargo xtask test-delivery` on an otherwise idle host. The same
period-probe image boots fifteen times in three rounds. Each round
uses a fresh V2 disk for each of instruction-clock and ordinary-clock
storage, then 1, 4 and 16 vCPUs for CPU service. The existing period,
weight, set and endpoint checks apply. The runner retains failures and
tries every case. Any failure returns a nonzero command status. Capture
`target/genesis/period-probe.delivery-*.serial` before repeating the
command. Every round has a distinct name within a run. Failed scenarios
can terminate before the normal halt or exit-code check. Keep them in
the results. The instruction clock does not establish wall-clock service.

## M162 — Reservation timing

Run `cargo test --locked -p nova-tests --test domains disk_` for active
and expired reservations, capped descendants and residual sectors after
meeting the request count. Run `cargo xtask test-delivery` to compare
both disk clocks. Inspect the per-boot `Shared writes:` counters in
the six disk logs. The second count is the number of mid-period
requeues, not completions. Full rollover and cancellation can account
for a difference. Verify the guaranteed writer's request, sector and
completed-byte minima independently of its aggregate rates.

## M163 — Match sustained CPU demand to fixed-work concurrency

Run `cargo xtask test-cpu-demand` for three cold boots per CPU count
(1, 4, 16) using the period kernel. A separate user fixture keeps one
worker on 1 vCPU or two workers on 4 and 16 vCPUs runnable through
the complete 1.5 s measurement window. The existing period probe
continues to use four. Both check matching parent and child counts,
coverage, minimum service and service per covered time. Each guest
retains the fixed-work, weight and exclusive-set phases. The host
checks all nine cases even after a miss. Inspect
`target/genesis/cpu-demand.demand-*.serial` and keep failed cases.

## CPU topology and wake regressions

Run `cargo xtask test-cpu-topologies` to supplement the existing 1/4/16
CPU demand matrix with 8/12/24/32 vCPUs. Run `cargo xtask test-wakes`
for five independent four-CPU domain boots. Check all results including
early failures. Serial logs in target/genesis use scale-1-N and
domains-wake-N suffixes. Archive them before repeating a run. The wake
ratio spans the complete domains workload. A pass cannot identify which
individual wake source caused a delay. See [ADR 0168](adr/0168-local-dispatch.md).

Run `cargo xtask test-cpu-inventory` for additional x2APIC guests with
2, 3, 6, 8, 12, 24, 32 and 64 vCPUs. Guests below 64 use 128 MiB,
the 64 CPU guest uses 256 MiB. This exercises the same boot and task
checks as `test-cpu-scale`, including the [single AP case](adr/0175-ap-probe.md).
Use `cargo xtask test-cpu-topologies` separately for sustained CPU demand.

For M176 replay `cargo xtask test-cpu-topologies` and
`cargo xtask test-cpu-demand`. A completed CPU scenario must exit 59
even when a service check subsequently fails. The host verdict also
requires every timing and service check. Inspect `Dispatch:` alongside
`Periods:` in the serial log. [Wait attribution](adr/0176-returned-loans.md)
is global. A zero count on one CPU is expected because there are no APs.

### Small-host runtime lock checks

Set `NOVA_LOCAL_SMP=1` for the local eight-vCPU ceiling. Presence of
the variable enables the profile. Unset it for the release matrix.
The QEMU builder checks the count before spawning any guest.
Use the same profile for both arms of a comparison.

```sh
export NOVA_LOCAL_SMP=1
cargo xtask check
cargo xtask profile-lock
cargo xtask test
cargo xtask test-cpu-demand
```

Lock profiles use 4 and 8 CPUs with the observer off and on. Demand,
isolation, delivery and task scale use 1/4/8. The extra topology
sweep uses 8 only. The local test suite substitutes 2/3/6/8 inventory
for the release 256/16 scale pair. Explicit oversized requests such
as test-cpu-scale are rejected. Local results do not certify release
topologies. Compare [call counts](adr/0176-local-yield.md) separately
from latency distributions and observer effects.

With `NOVA_LOCAL_SMP=1 cargo xtask profile-lock`, every 1280-worker
profile must report direct AP switches and nonzero resident reuses.
Each primary permits up to seven fresh successors. Timer switches
cannot exceed preemptions and other switches require served yields.
Also run `NOVA_LOCAL_SMP=1 cargo xtask test-cpu-demand` to check
weighted and guaranteed service under sustained compute load.

The lock profile also requires a nonempty SELECT histogram for
collection and refill after period processing. Compare it separately
from the overall HOLD distribution. Check `BSP unconfirmed halts`
even on a passing run. The wake ratio and aggregate halt coverage
gates remain unchanged.

The 1280-worker workload changes the first tenant's live weight,
reads it back, restores it, and checks mailbox progress and reclamation.
The lock profile additionally requires nonzero AP task queue switches
within resident reuses and nonzero policy recalls. Counts cover the
whole epoch. Compare them with [the local data](measurements/176-task-queues.txt).

The lock profile requires positive `BSP local ticks` in every guest.
These are completed PIT renewals of fixed tasks with no runtime ticket.
Run the demand, storage progress and wake suites to cover the shared
fallback. Check AP exit and task retirement totals in the serial logs.

Each lock profile must observe at least 1280 completed BSP frame-window
transactions, one required per successful worker spawn. The count
includes other calls and error returns. The independent spawn, teardown,
reply and accounting checks still establish workload completion.

Check for positive `AP empty queue admissions` in each profile. This
counts insertion into a previously empty AP task queue. It is separate
from direct switches, which require an actual execution claim.

Every lock profile requires positive `BSP mailbox replies`. This counts
committed AP replies consumed by the BSP. The existing wait, reply-value,
AP call conservation, wake coverage and teardown checks remain active.

The lock profile prints up to eight `Contended hold` samples.
Interpret source locations against the exact build. These are whole
hold times sampled when at least one AP was attempting a runtime
call near release. Compare with the AP_WAIT and HOLD distributions
and [diagnostic notes](adr/0176-runtime-diagnostics.md).

[Local runtime watch](adr/0176-local-runtime-watch.md) checks the
per-CPU runtime sequence at local return points in lock-profile builds.
A failed try-lock counts as an attempt. The host test
`runtime_watch_distinguishes_callers_and_counts_deferred_and_failed_attempts`
checks the counter independently. Positive local path counts and a
successful guest exit are both necessary.

### BSP ownership

With NOVA_LOCAL_SMP=1, run cargo xtask test-fpu-context. The scheduler
guest runs twice with 1 and 4 vCPUs and expects exit 51 both times.
Check scheduler-probe.128.serial and scheduler-probe.128.4.serial under
target/genesis. A missing AP, invalid root alternation or runtime
attempt during local switching fails the probe. Console probes built
with dispatch-check also verify the BSP attempt count across local
yield. These checks do not certify shared SMP selection.

The lock-profile image alone also runs a two-worker phase during
buffer setup, before the 1280-worker peak. One owner keeps yielding
until cancellation. Another alternates clock calls, compute bursts and
yields while the supervisor yields and checks its reply. The supervisor
rejects a mismatched response or a ten-second timeout. The ordinary
task-scale image retains the original workload.

Read the four BSP mixed switch counters as voluntary switches, PIT
switches, switches with AP local yield progress since admission or the
previous switch, and admissions. The unobserved runs require both switch
kinds and AP progress. Each local return checks the BSP runtime attempt
counter against trap entry. Another scheduler writer can withdraw the pair even
before the first turn. Compare whole-profile ticket distributions only
against the same workload and observer mode.

The diagnostic observer now inspects the pair in place. The lock
profile requires nonzero BSP pair inspections with the observer on
and zero with it off. The counter is per program and counts validated
snapshots, including repeated observations of the same pair.

## AR2 and AR3 development checks

Run from a fresh workspace with QEMU, firmware and image tools available.
Use one xtask at a time. The matrix is limited to eight vCPUs.

```sh
export NOVA_LOCAL_SMP=1
cargo test --locked -p nova-tests --test handoff
cargo test --locked -p xtask console::
cargo xtask test-task-scale
cargo xtask benchmark
cargo xtask profile-lock
cargo xtask test-cpu-demand
python3 tools/ar3.py
```

Keep individual exit statuses and failed serial traces. The report reads
the most recent artifacts under target/genesis. Do not mix old and new
files after a partial run. The workflow retains a failing status if any
command fails. The extractor checks sample completeness and CPU ledger
conservation. Charged time exceeding elapsed time fails extraction
as D16 and blocks release. No old period threshold was relaxed.

Benchmark windows each cover 1,024 IPC round trips after 32 warmups.
One vCPU uses the private BSP borrow. Wait and hold histograms must be
absent there and are mandatory on SMP. The local scale test runs with
one observer where available. The two-vCPU demand control uses the
period probe's single-workload command `run cpu unobserved` to leave an
AP available. It still requires AP renewal and the full two-worker
guarantee. Observer suppression lasts until the end of that guest boot.
See the [AR3 report](measurements/ar3/README.md).

### M177 BSP path coverage

With NOVA_LOCAL_SMP=1, run cargo xtask profile-lock at four and eight
CPUs with observation off and on. BSP paths has two triples, yield
then PIT. Each reports zero-attempt decisions, decisions with runtime
attempts and total attempts including retries. Both decision counts
together across both traps must match BSP decisions field one. The
last field of BSP decisions now counts local retained ticks. It was
a priority fallback in the earlier quantum measurements. Both the
retained ticks and successful rotations must fit the corresponding
zero-attempt counts. A zero-attempt decision can have no competition.

### BSP FIFO and AP stack screen

With NOVA_LOCAL_SMP=1, run cargo xtask profile-lock. Check the 512
clock/yield phase, both worker completions and service renewal counts.
BSP queue columns give appended, started, withdrawn, rotations and direct
worker-to-worker timer switches. Started plus withdrawn must equal
appended. Inspect the last column across runs for positive coverage.
A timer need not arrive at exactly the same point under QEMU.

After test-wakes and profile-lock, screen the linked images with LLVM:

```sh
python3 tools/check_dispatch_stack.py target/genesis/build/{serial-console-probe,lock-profile}/x86_64-unknown-none/release/nova-kernel
```

This flags fixed RSP reservations over one page in the first 25 lines
of each matched publication or restoration prologue. The threshold
leaves space for callers on the 8 KiB interrupt stack. It cannot prove
a complete path fits. Review pushes, dynamic adjustments, inlining,
nested calls and other optimized configurations separately.

BSP FIFO renewals are a subset of BSP service renewals. Each renewal
consumes at least two worker turns, each FIFO renewal at least two
additional turns. Both profile-lock and the AR3 reader check this
bound and positive FIFO coverage. Host tests omit each possible turn
in two rounds of two to eight workers and check evidence consumption.

### Shared dispatch outcomes

In profile-lock only, BSP shared outcomes contains three groups of
16 values. Groups are yield, PIT without period change, PIT with
period change inside roll_cpu_period. Each group reports eight event
counts followed by eight runtime attempt counts in the same order.

| Index | Initial shared decision |
| --- | --- |
| 0 | Fixed to fixed |
| 1 | Fixed to dynamic |
| 2 | Dynamic to fixed |
| 3 | Dynamic to dynamic |
| 4 | Requeue for AP placement |
| 5 | Throttle |
| 6 | Retain fixed |
| 7 | Retain dynamic |

Fixed means a slot below TASK_COUNT. A handoff records the placement
decision and does not imply that a remote CPU executed the task.
Attribute retries including idle reselection to the initial decision.
A period changed before acquiring RUNTIME does not count as a roll by
this handler. Totals must match BSP paths independently for yield and
timer, including all attempts. These counters measure outcomes, not
the time spent in each or the reason a local attempt rejected a task.

BSP last returns is a subset of BSP restart offers with the same
published, started and withdrawn columns. The loan count is sampled
after consuming the return at admission. Require a real first switch,
exact conservation and no subset exceeding the corresponding total.
The single-worker phase sends eight unique requests before spawning
a companion, verifies ordered replies following clock and yield, and
bounds elapsed time. Counters cover the whole run. No specific request
is assumed to migrate to an AP.

The mixed-payer probe sends distinct requests to two sibling domains
at peak occupancy. Each executes 128 timed bursts with a clock call
and yield. Require ordered matching by destination, positive CPU time
growth in each domain and a ten-second timeout. Scale sibling progress
reports elapsed ns and each CPU delta in ns. BSP mixed payers gives
yield switches, timer switches and selections that promoted a waiter
ahead of the worker head while different payers were resident. Each
is a subset of local switches. Require all three across profile-lock.
One arm may serialize the requests and report no simultaneous residency.

### Busy AP queues

After the sibling probe, change weights of twelve independent tenants
to 101 through 112. Start a spinning child in each and repeat the
sibling work. All tenants retain existing mailbox contenders. Check
positive progress of both siblings within ten seconds and positive
minimum CPU delta across the twelve background tenants. The sample
interval includes setup and reading of the domain counters. It does
not demonstrate a particular thread's CPU share. Existing cancellation
and charge reconciliation follow the probe.

BSP remote competition counts complete local yield and timer switches
beside ordinary remote work with no idle AP. BSP worker peers counts
the subset of all local switches made without the supervisor. These
two sets can overlap. Require nonzero worker-only yield and timer
switches in each arm. Exclude both from the supervised queue, mixed
payer and service renewal bounds. The linked stack screen includes
the shared install function after extracting it from publish.

For each local lock profile arm, require positive AP competing yields
bounded by AP queue switches, direct switches minus timer switches and
total slices minus direct switches. A competing yield must claim a
different slot. The trap-to-resume assertion covers each such claim.
See [the paired trials](measurements/177-relay.txt).

Each lock profile arm also requires a positive count of weighted AP
local switches bounded by all AP task queue switches. Keep the fixed
workload alongside the forward and reverse CPU windows. It detects
regressions missed by the pressure profile when heavy workers cannot
be redistributed during the tail of a batch.

The mixed dispatch profile retains the two 128-burst sibling probes
and adds a separate timed pair between them. Each worker runs 128
one-millisecond bursts and yields. The supervisor spends two milliseconds
per polling turn. Require both charges and replies within ten seconds.
The preexisting cross-arm timer requirement remains in force. Report
mixed queue counts over the complete run. They do not identify a
particular pair of tasks or prove a payer change on every turn.

Use `NOVA_LOCAL_SMP=1 cargo xtask test-keyboard` to isolate the QEMU
keyboard and scrollback scenario. A monitor command can finish before
a redraw. Require a complete history frame before each restoration
action, then poll screenshots for up to two seconds within the guest
deadline. Do not repeat the input. Retain byte-for-byte comparison
against the live frame after End, Page Down and typing.

The BSP handoff destinations row has three groups for yield, PIT
without rollover and PIT with rollover. Each group counts the same
slot, a fixed slot and another dynamic slot on one ticket, then again
on multiple tickets. Sum events against shared outcome 4. Each
multi-ticket event requires at least one additional attempt and any
extra attempt requires a multi-ticket event.

For each profile require a nonzero migratable BSP renewal count
bounded by all BSP timer renewals. AR3 also checks that the renewal
count fits the local timer path total. Compare combined yield and
timer attempts as well as destination counts.

Run `NOVA_LOCAL_SMP=1 cargo xtask test-wait-queue` for paired 4 and 8
vCPU QEMU boots. Both images use the task-scale kernel, a runtime observer,
64 tenants, 20 workers each, the same capabilities and the same replies.
Only the wait operation differs. After a 200 ms settling interval the
supervisor samples all tenant clocks around at least 200 ms without
requests. Sequential reads add time and skew. Require positive CPU in
the exclusive polling control and zero in the FIFO case. Check one vs
twenty registrations at the first endpoint, all 64 peak replies, all
20 distinct notifications on close, normal cancellation, resource
conservation and exit 59. Existing test-task-scale and profile-lock keep
the original single-waiter load. See [measurements](measurements/177-receivers.txt).

### Parked receiver on a busy AP

Run `NOVA_LOCAL_SMP=1 cargo xtask test-home-wake`. Two vCPUs run
the lock-profile kernel without an observer. An independent tenant
yields continuously beside a receiver. The supervisor sends 128
numbered requests one at a time with a 1 ms gap. The guest must
verify each reply, peer progress, cancellation and release of frames,
mailboxes, grants and tasks. The host checks CPU conservation,
successful completion, exit 59 and at least one direct AP switch.
The four AP mailbox wakes fields are publications, direct starts,
AP loop starts and recoveries before entry. The latter three must
sum to the first. This command complements the unchanged pressure
profile. The gap and supervisor polling preclude interpreting guest
elapsed time as a per-message latency distribution.

### AP admission evidence

With NOVA_LOCAL_SMP=1 run cargo xtask profile-lock and test-home-wake.
The arrivals, backlog and mailbox wakes rows report publications,
direct first starts, AP command loop first starts and recovery before
entry. Backlog counts arrivals when the local loan ledger already held
at least 16 records, including running or stopped records. Mailbox
wakes may overlap backlog. tools/ar3.py checks conservation, subset
bounds and direct backlog coverage over the four local profiles. It
also needs the other AR3 inputs. Reusing older inputs does not qualify
as a new full AR3 run.

### Remote AP timer coverage

Run cargo xtask profile-lock with NOVA_LOCAL_SMP=1. For each arm read
the AP timer placement row as empty, own, remote, owners advanced,
busy and claimed. The first three partition locally renewable timer
departures reaching placement. The last three are successive subsets
of remote. The timer field of AP remote placement switches counts
successful starts. AP timer switches also includes bank handoffs.
Scale timer CPU minima reports the smallest domain CPU delta in ns
among twelve weighted and eight ordinary tenants, respectively.
These are domain totals across workers. Both must be positive.
The existing peak and weighted phases precede the additional load.
Whole-program counters across these workload versions are unsuitable
for speed comparisons.

### Preempted tenant service

Use NOVA_LOCAL_SMP=1 cargo xtask profile-lock 4 observed for the
original low-service case. Diagnostic runs accept 4 or 8 and observed
or unobserved. They replace the selected serial log. Run the normal
profile-lock command for fresh cross-arm evidence. The same per-arm
validator reads all twenty domain deltas after the interval, verifies
both reported minima and rejects less than one AP quantum of cumulative
CPU per participating domain in the one-second probe. This workload
regression floor detects polling-only progress. It is not a reservation
or proof that the spinner itself ran. Use test-cpu-isolation for
guarantees, weight reversal and dedicated CPUs.

### Equal work across CPU counts

`cargo xtask test-fixed-work` runs the same sixteen workers on 1, 2, 4 and
8 vCPUs without the observer. One phase computes, the other exchanges 128
messages in each direction between eight independent pairs. The guest
checks every result. The command prints the median, minimum and maximum of
six rounds and the speedup over one vCPU. Times are not gated. Use it for
throughput claims and repeat it on a quiet host.

A last phase destroys half of the pairs while all exchange. The others must
finish in order. The command also prints `local`, the waits and answers
served without RUNTIME, and fails if there are none on 4 or 8 vCPUs.

### Fixed work on a physical machine

`cargo xtask fixed-work-image` writes `target/genesis/fixed-work-hardware.img`
for a USB stick. See the [ADR](adr/0180-hardware-image.md).

1. Write the image to the whole stick, not to a partition. This erases it.
2. Turn Secure Boot off and boot the stick in UEFI mode.
3. Choose 1, 2, 4, 8 or all CPUs. After 20 seconds 8 is chosen.
4. Photograph the screen when it says `Record this screen.` Then restart.
5. Repeat each count at least five times and vary the order.

Report the processor, `CPUs: X of N in use` and every round, not only the
median. Keep failed runs, including the red banner.

`cargo xtask test-fixed-work-image` boots the image in QEMU with 1, 4 and 8
vCPUs through the menu's timeout and requires complete results.

### Hold time by site and phase

A `lock-profile` image prints cumulative `Runtime hold:` lines before each
`Scale:` line. Split them by phase with
`python3 tools/lock_phases.py target/genesis/lock-profile.lock-4-false.serial`.
Compare hold time and elapsed time, not only the number of acquisitions.
