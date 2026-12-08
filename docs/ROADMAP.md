# Roadmap

NovaOS is a server operating system for hosting, built to control and isolate each tenant's CPU, memory and disk resources ([Vision](VISION.md)). See the [NovaOS 0.2.0 Tenant Isolation Preview roadmap](ROADMAP-TENANT-ISOLATION.md) for planned work and release acceptance criteria. The superseded [Desktop Preview roadmap](ROADMAP-DESKTOP-PREVIEW.md) records Milestones 067 to 092.

| Milestone | Scope and evidence |
| --- | --- |
| 001 Genesis | Reproducible ELF boot, serial identity, checked memory report and terminal panic path under QEMU. See the acceptance record. |
| 002 Physical memory ownership | Validate a kernel-owned copy of the Limine map and issue 4 KiB frames from usable ranges. Exercise malformed maps and fragmentation on the host and exhaust the allocator at two QEMU RAM sizes. Record allocation cost and space overhead on a stated configuration. |
| 003 Kernel paging and exception reporting | Switch to kernel-owned four-level paging and stack, verify write and execute protection, and diagnose fatal exceptions over COM1. |
| 004 Physical frame mapping | Keep the allocator live across CR3, map one owned physical frame through a temporary kernel window, and verify remapping, TLB invalidation and execute protection. |
| 005 Emergency exception stack | Install a kernel TSS and a guarded double-fault stack. Verify that a hardware double fault reaches COM1 when the ordinary stack is unavailable. |
| 006 User-mode bootstrap | Run one built-in payload at CPL 3, enter the kernel on the TSS stack, and verify that a user read of a supervisor page faults. |
| 007 Task address spaces | Boot two CPL-3 tasks with distinct roots and private stacks at the same virtual address. Verify separation and switch to the second task when the first exits. |
| 008 Capability-checked IPC | Send and receive one word through a bounded mailbox. Verify allowed calls, denied handles and rights, backpressure, and draining after sender exit. |
| 009 First user service | Run an increment service behind capability-checked request and reply mailboxes. Resume the client after service exit or fault and verify its result. |
| 010 Task frame reclamation | Retire each task under the bootstrap root, scrub its private frames, and verify that the frame allocator can issue them again. |
| 011 Service restart | Rebuild the service once on its five reclaimed frames. Reject the previous generation's IPC handles and verify a new reply after a service fault. |
| 012 User ELF loading | Boot a separately linked user executable from a Limine module, enforce text and data permissions, and reject a malformed executable before creating a task. |
| 013 Timer scheduling | Preempt two runnable user tasks from PIT interrupts and verify that their address spaces and integer contexts survive repeated switches and service exit. |
| 014 Blocking IPC | Wait for mailbox delivery or closure without polling. Revoke task capabilities at retirement and verify cancellation and stale handles across service restart. |
| 015 Service isolation | Run two clients and two services. Verify that the doubling service completes an in-flight request while the increment service faults and restarts on its own frames. |
| 016 First prototype acceptance | Boot the production disk, validate both service replies and final CPU state, and compare the release ZIP against a clean source archive in CI. See the [prototype acceptance guide](milestones/016-prototype.md). |
| 017 Interactive boot console | Read commands over COM1 and inspect boot information before choosing to start the demo or halt. Verify both choices and invalid input in QEMU. |
| 018 Repeatable console sessions | Return to the prompt after task completion or fault, reset IPC state and reuse all 24 private task frames on subsequent runs. |
| 019 Standalone user program | Select and run a second ELF from the console. Give it character output through a capability-checked user gate and verify isolated failure handling. |
| 020 Interactive increment service | Pass a console-supplied number to a user client. Start only the increment pair, deliver the request and reply over capability-checked IPC, and verify decimal output, fault recovery and frame reuse. |
| 021 User task launch | Let a permitted user task start a validated boot ELF, get its task ID, wait for exit or fault, and start a replacement while reusing the retired frames. |
| 022 User service supervisor | Run `init` in user mode, supervise two services, restart the faulted worker under a new ID and keep the health service running. |
| 023 IPC endpoint grants | Let `init` grant request and reply rights to a child worker, revoke the grant and discard pending data on fault, and verify that the replacement receives fresh handles. |
| 024 User shell and RAM filesystem | List and run named ELF files in a user shell, accept separately built files at image packaging, and return to the shell after a child exits or faults. |
| 025 Virtual data disk | Add polled ATA sector I/O and a persistent shell note. Verify that a fresh guest reads the latest note from the same disk. |
| 026 Persistent named files | Store a bounded directory of text files on the existing data disk. Verify listing, replacement, deletion and recovery while preserving the earlier note format. |
| 027 Multiline files | Append lines across separate shell commands, persist longer files in packed directory snapshots and recover across legacy and packed versions. |
| 028 Child completion details | Carry the full exit status or CPU exception vector from a shell child to its parent and preserve the original wait ABI. Verify fault recovery, a nonzero 64-bit status and successful reuse of the private frames. |
| 029 Multi-page user ELF | Add an extended fixed layout with up to four pages per segment, keeping the legacy layout. Verify execution from the second text page, initialized and zero-filled data, frame reuse and permissions. |
| 030 ELF segment placement | Validate each PT_LOAD independently, budget total mapped pages, allocate only the page tables required by the declared addresses, and run a larger three-segment ELF from the RAM filesystem. |
| 031 User heap | Grow a private zero-filled heap on demand, reject requests above the per-task bound, and verify NX, unmapped pages and frame reclamation on exit or fault. |
| 032 Heap page release | Remove pages from the live heap tail, scrub and recycle their frames, and verify that removed pages fault and are zero-filled when added again. |
| 033 Process arguments | Pass shell arguments through a validated caller stack range into a private child argc/argv block and preserve the original spawn contract. |
| 034 Rust user allocator | Provide a process-wide GlobalAlloc over the heap gates. Verify collection growth, aligned and reused allocations, recoverable exhaustion and return of free tail pages. |
| 035 Rust process startup | Provide a reusable entry stub, a bounded argument decoder, fallible console output and task exit. Run standalone echo and allocator applications through the same entry API. |
| 036 Application file reads | Let shell children read saved text into a validated private stack packet. Verify reboot persistence and run a standalone cat application. |
| 037 Application file writes | Give a shell child an explicit write grant at launch, use the existing alternating directory commit, and verify that the grant expires on exit or fault. |
| 038 Application directory listings | Return names and exact sizes from one validated directory snapshot. Verify empty and populated listings, including after reboot, and provide a standalone ls application. |
| 039 Application directory mutations | Reuse the writer grant to rename and remove saved files, detect destination conflicts, and verify that the directory changes survive reboot. |
| 040 Multi-sector directory snapshots | Store up to 16 files in checksummed four-sector snapshots, read earlier disks, and verify migration and recovery from a damaged newest snapshot. |
| 041 File range reads | Read saved text in bounded chunks from explicit offsets, verify EOF and short reads, and stream the standalone cat application. |
| 042 File range writes | Let a granted application overwrite a byte range or extend an existing saved file, and verify rejection of gaps and persistence after reboot. |
| 043 Block device contract | Route note and directory reads and durable writes through a sector device, and verify interrupted commits with a host fault-injection device. |
| 044 Separate file catalog and data | Store file data in separate sectors, raise the file limit to 4096 bytes, and preserve migration and fallback from prior disk formats. |
| 045 Storage application acceptance | Persist a 4096-byte file from a granted process, read it from standalone cat after reboot, and verify the full previous version after payload corruption. |
| 046 Bootstrap framebuffer | Map a validated Limine framebuffer in the kernel root, draw the first NovaOS start screen, and verify both its QEMU pixels and serial fallback. |
| 047 Window console | Poll the QEMU PC keyboard and mirror the boot console, shell and permitted application output to the framebuffer. Verify commands typed through the emulated keyboard. |
| 048 Console scrollback | Retain 64 earlier framebuffer lines, navigate with Page Up and Page Down, and return to the live prompt with End or text input. |
| 049 Native package format | Build and inspect versioned local NovaOS packages on the host. Run a packaged application through the boot filesystem in QEMU. |
| 050 Persistent binary storage | Store four binaries up to the native package size, verify them from the boot console, and recover the previous data after an interrupted update. |
| 051 Launch applications from disk | Start verified raw ELFs and native packages from the shell using private, reclaimable executable mappings. |
| 052 Local package management | Install, list, run and remove native packages using a persistent registry. Keep their staged source pinned while installed. |
| 053 Local package updates | Replace a registered package with a newer staged version. Preserve the preceding executable while its registry snapshot is recoverable. |
| 054 Local package dependencies | Validate required package names and minimum versions across installation, updates and removal. Preserve the dependency graph across reboot. |
| 055 Signed local package repository | Authenticate an Ed25519 index and each selected package before staging it on disk. Reject altered files, altered metadata and untrusted signing keys. |
| 056 HTTPS package retrieval | Fetch an explicitly selected version from a time-limited signed repository on the host, verify it and stage it on the guest data disk. |
| 057 Virtio network discovery | Read the PCI identity, MAC address and link state of a Virtio Ethernet adapter from the boot console. Verify the adapter-present and adapter-absent paths in QEMU. |
| 058 Virtio Ethernet queues | Configure and reclaim polling RX and TX queues. Verify Ethernet transmission and reception with two ARP exchanges per probe and repeat the probe in the same guest. |
| 059 DHCP and IPv4 echo | Acquire an address and mask from DHCP, resolve the directly attached DHCP server through ARP and validate an IPv4 ICMP echo reply. |
| 060 Saved IPv4 configuration and application UDP | Remember DHCP configuration across console commands, revalidate it at use, and exchange bounded UDP datagrams with one on-link peer from an explicitly granted application. |
| 061 IPv4 default route and DNS | Learn the gateway and DNS server from DHCP, resolve names to IPv4 addresses and send application UDP through the gateway to an off-link peer. |
| 062 Bounded TCP client | Connect to a selected peer from an explicitly granted application, send one request, receive a bounded reply across TCP segments and close the connection. |
| 063 TCP streams | Keep a client connection across syscalls, send and receive chunks, and close it on explicit shutdown or task retirement. Verify a transfer larger than the one-shot ABI in both directions. |
| 064 Verified HTTPS client | Validate a TLS 1.3 certificate chain, name and validity before fetching and hashing a bounded HTTP response in an application. |
| 065 Guest signed repository | Fetch a selected native package inside NovaOS over HTTPS, validate the signed index and package, and stage it to the writable data disk for installation. |
| 066 Repository dependencies | Resolve minimum-version requirements against the installed registry and a signed repository. Authenticate the full set and publish its installs and updates in one registry transaction. |
| 067 Boot VFS | Expose read-only boot files and directories through task-owned handles. Freeze and test a recoverable Milestone 066 disk fixture and define the writable volume, import and package publication contracts. See the [acceptance record](milestones/067-boot-vfs.md). |
| 068 Writable data VFS | Mount persistent hierarchical storage, import the Milestone 066 format, and move native packages to a recoverable registry with 16 entries. See the [acceptance record](milestones/068-writable-data-vfs.md). |
| 069 Virtio block device | Use Virtio-blk for the writable data volume and preserve ATA compatibility. Exercise cache-flush errors, retry, read-only media and recovery. See the [acceptance record](milestones/069-virtio-block.md). |
| 070 GPT data partition | Discover the NovaOS data partition, validate mirrored tables and bound every filesystem request to the selected extent. See the [acceptance record](milestones/070-gpt-data-partition.md). |
| 071 Block cache | Cache sectors of the mounted data volume while preserving synchronous writes and recovery after I/O errors. See the [acceptance record](milestones/071-block-cache.md). |
| 072 Package source reclamation | Reclaim sources when a registry publication displaces their last reference. Preserve the previous generation and verify atomic recovery. See the [acceptance record](milestones/072-package-source-reclamation.md). |
| 073 ACPI CPU topology | Identify enabled processors and match the bootstrap CPU before AP bring-up. See the [acceptance record](milestones/073-acpi-cpu-topology.md). |
| 074 Additional processor startup | Start APs on separate guarded kernel and emergency stacks and park them with interrupts masked. See the [acceptance record](milestones/074-ap-startup.md). |
| 075 Local APIC interrupts | Deliver directed wake IPIs and verify local one-shot timers on started APs. See the [acceptance record](milestones/075-apic-interrupts.md). |
| 076 Shared page TLB shootdown | Synchronize one shared mapping and require every AP's acknowledgement before returning its frames to the allocator. See the [acceptance record](milestones/076-shared-tlb.md). |
| 077 Task address-space residency | Track loaded task roots per CPU and make both page-table edits and frame reclamation exclusive with residency. Verify the retirement gate on an AP in QEMU. See the [acceptance record](milestones/077-address-space-residency.md). |
| 078 User x87 and SSE context | Preserve independent floating-point and SSE state across task switches, and initialize fresh state on task creation and restart. See the [acceptance record](milestones/078-fpu-context.md). |
| 079 Exclusive task execution ownership | Retain one CPU owner across temporary switches to the bootstrap root, and exclude retirement until the owner and hardware pins leave. Verify BSP–AP handoff. See the [acceptance record](milestones/079-scheduler-ownership.md). |
| 080 User slices on application processors | Run ring-three slices on APs that end at a system call, local timer interrupt or exception with the full context saved for any CPU to resume. See the [acceptance record](milestones/080-ap-user-dispatch.md). |
| 081 Cross-CPU run queue and wakeups | Share runnable AP tasks through one FIFO, requeue preempted tasks and wake idle APs through an announce-and-check idle set. See the [acceptance record](milestones/081-cross-cpu-run-queue.md). |
| 082 System calls from AP tasks | Settle system calls on the AP that owns the task: serve yields, deny calls that need capabilities and forward console writes to the BSP. See the [acceptance record](milestones/082-ap-system-calls.md). |
| 083 Revocable shared buffers | Let a supervisor grant zero-filled buffers to its children read-only or read-write, and remove every mapping on revocation, destruction, exit or fault before scrubbing the frames. See the [acceptance record](milestones/083-revocable-shared-buffers.md). |
| 084 Pointer input and desktop prototype | Decode PS/2 mouse packets beside the keyboard. Drag and focus two windows under a software cursor on the framebuffer from a polled event loop. See the [acceptance record](milestones/084-pointer-desktop-prototype.md). |
| 085 User-space desktop with a display grant | Move the desktop into a user program that the shell starts with `run-desktop`. Map the framebuffer into that task alone and deliver keyboard and pointer events to it until it exits. See the [acceptance record](milestones/085-user-space-desktop.md). |
| 086 Client surfaces in shared buffers | Start the desktop with `run desktop` as a server whose two client tasks draw into shared-buffer surfaces. Composite presented frames, route keys to the focused client and survive a client fault. See the [acceptance record](milestones/086-client-surfaces.md). |
| 087 Versioned client protocol with focus and pointer events | Version the surface header and replace the key ring with an event ring. Send focus changes, and presses on a surface in surface coordinates, only to the client of the focused window. See the [acceptance record](milestones/087-client-events.md). |
| 088 Off-screen composition in the desktop server | Compose each repaint off-screen in bands from the task heap and copy finished pixels to the framebuffer, so every damaged pixel is written once. See the [acceptance record](milestones/088-off-screen-composition.md). |
| 089 Whole console writes from user tasks | Print up to 256 bytes from a task's stack in one call, validated before printing, so kernel reports cannot split a Rust program's line. See the [acceptance record](milestones/089-whole-console-writes.md). |
| 090 Desktop restart after a server fault | Let the boot console restart a faulting desktop server twice per `run desktop`, with every grant released between runs, and return to the prompt after a third fault. See the [acceptance record](milestones/090-desktop-restart.md). |
| 091 Window applications from the RAM filesystem | Give window applications a client library and run a notes editor, a separate executable that the desktop server finds by name and starts by catalog index, in the second window. See the [acceptance record](milestones/091-window-applications.md). |
| 092 Pointer drags in client surfaces | Let a press on a surface hold the pointer for its client, which receives coalesced moves in surface pixels and the release, clamped to its surface, in protocol version 2. See the [acceptance record](milestones/092-surface-drags.md). |
| 093 Tenant resource model | Record that NovaOS hosts tenants with guaranteed and limited CPU, memory and disk resources. Define resource domains, guarantees, limits, weights and the threat model, and replace the 0.2.0 roadmap. See the [acceptance record](milestones/093-tenant-resource-model.md). |
| 094 Resource domains | Add the domain tree with a permanent root and system domain, membership of every task, per-task domain capabilities with rights, spawning into a domain and teardown that cancels and reclaims every task below it. See the [acceptance record](milestones/094-resource-domains.md). |
| 095 Memory accounting | Charge every frame of an address space and every shared-buffer frame to one domain, report a domain's frames through its capability, and check the counters against the frames held and at teardown. See the [acceptance record](milestones/095-memory-accounting.md). |
| 096 Memory guarantees and limits | Give every domain a memory guarantee and limit with admission control, admit every charge against the limits and the unused guarantees, and show that a victim gets its whole guarantee while an adversary takes every other frame. See the [acceptance record](milestones/096-memory-guarantees-and-limits.md). |
| 097 Kernel object limits | Charge task slots, domain table entries, buffers and grants to domains with the guarantees and limits of memory, and show that an adversary cannot take a victim's guaranteed task slot or domain entry. See the [acceptance record](milestones/097-kernel-object-limits.md). |
| 098 Target server profile | Record the server class NovaOS is designed for and the 0.2.0 release target, the design rules that keep structures on that path, and add kernel object scale and a scalable volume format to the roadmap. See the [acceptance record](milestones/098-target-server-profile.md). |
| 099 Kernel object memory | Keep domain records in kernel object pages charged as frames to the parent, raise the tree to 1024 domains with a depth limit, update accounts in time proportional to depth, protect guarantees under limited ancestors and add capability release. See the [acceptance record](milestones/099-kernel-object-memory.md). |
| 100 Capability tables | Keep each supervised task's capability table in a kernel object page with 256 slots, charged to the task's domain as a frame, so a supervisor holds a capability for every domain it manages. See the [acceptance record](milestones/100-capability-tables.md). |
| 101 Buffer records | Keep each shared buffer's record and grants in a kernel object page charged to the creator's domain as a frame, raise the buffer table from 2 to 512 entries and record the layout of kernel object memory in the ABI crate. See the [acceptance record](milestones/101-buffer-records.md). |
| 102 Frame recycling | Extend the allocator's recycled-frame stack with storage sized from the memory map, one word per usable frame, so that returned frames are no longer bounded by a 416-entry pool, and show in the frame probe that every frame fits back and is reissued in order. See the [acceptance record](milestones/102-frame-recycling.md). |
| 103 Task records | Keep each task slot's address space, context, child state and domain charges in a task record, page the domain supervisor's children into kernel object memory with one frame charged to the child's domain until its parent collects it, raise its tree from 3 to 1021 tasks and key buffer grants by task slot. See the [acceptance record](milestones/103-task-records.md). |
| 104 Tenant mailboxes | Let the domain supervisor's tasks create mailboxes in a tenant's domain, each record in a kernel object page charged as a frame with a new Mailboxes quota, grant send and receive rights to tasks, carry values through them and destroy them with their domain. See the [acceptance record](milestones/104-tenant-mailboxes.md). |
| 105 Tenant scale scenario | Add `run tenants`, the domain supervisor's scale scenario on a tree that holds the machine's memory, and check on QEMU that 64 tenants with running tasks and mailboxes are created, charged and destroyed while an adversary that takes every free mailbox entry leaves their guarantees intact. See the [acceptance record](milestones/105-tenant-scale-scenario.md). |
| 106 Heap quotas | Replace the per-task 16-page heap constant with the domain's frame quota: move the heap to a 1 GiB region at `user::HEAP_BASE` with page tables allocated on demand, admit and charge growth for its pages and tables, and check on QEMU that a tenant's heap grows to its domain's limit of 1024 frames and returns every frame at teardown. See the [acceptance record](milestones/106-heap-quotas.md). |
| 107 Image quotas | Replace the per-task 64-page ELF budget: bound only the image pages that hold file bytes or are shared by the file size, map writable segments' zero-filled tails from frames charged to the task's domain with page-table-recorded leaves, and check on QEMU that a program with 4 MiB of BSS runs and returns every frame. See the [acceptance record](milestones/107-image-quotas.md). |
| 108 CPU topology scale | Raise the CPU topology to 256 logical CPUs with 256-bit CPU sets and a 32-bit residency word, reach local APICs in x2APIC mode through MSRs, map AP stacks from frames instead of a static image reservation, wake one idle CPU per queued task, and discover and report NUMA nodes from the SRAT and SLIT. Check on QEMU that 256 vCPUs in two nodes start, take interrupts and shootdowns and run the AP probes. See the [acceptance record](milestones/108-cpu-topology-scale.md). |
| Following milestones | Implement kernel object scale and per-domain CPU and disk control in the order of the [Tenant Isolation Preview roadmap](ROADMAP-TENANT-ISOLATION.md). |

SMP work requires per-CPU ownership and interrupt-safe primitives. Dynamic ELF loading and transferable capabilities remain open.


## Package management plan

1. Completed in 050. Add binary file storage with enough capacity for native executables, preserving access to existing data disks.
2. Completed in 051. Load validated executables from persistent storage and expose them to the shell.
3. Completed in 052. Add local `pkg install`, `pkg list`, `pkg run` and `pkg remove` with an installed-package registry. Verify installation and removal across reboot and recover a consistent previous registry after an interrupted or damaged write.
4. Completed in 053. Add atomic local updates with numerical version comparison and recovery of the preceding executable.
5. Completed in 054. Add local dependency metadata and minimum-version validation.
6. Completed in 055. Build and verify signed local repository snapshots with an explicit trust key.
7. Completed in 056. Fetch packages using host HTTPS and enforce a signed validity window.
8. Bring up guest networking. Milestones 057 to 063 cover adapter discovery, Ethernet queues, DHCP/IPv4, application UDP, the IPv4 default route, DNS and outgoing TCP streams.
9. Completed in 064 and 065. Verify HTTPS in a guest application and use it to retrieve and stage a selected package from a signed repository.
10. Completed in 066. Retrieve required packages automatically using the signed index and local dependency rules.
11. Completed in 068. Use the writable VFS for staged binaries and a 16-entry registry with two recoverable generations. Verify migration and install five signed and local packages in one guest.

Native packages follow the NovaOS application ABI. Compatibility with programs built for other systems is a separate track.
