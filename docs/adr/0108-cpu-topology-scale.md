# ADR 0108 — x2APIC, 256 logical CPUs and NUMA topology

Roadmap item 7 moves ordinary tasks onto every CPU of the server class in [ADR 0098](0098-target-server-profile.md). That class has 256 logical CPUs in up to 8 NUMA nodes. Until now the kernel held at most 64 processors. It reached their local APICs only through the xAPIC page, whose 8-bit destination cannot name APIC ID 255 or above. CPU sets were 64-bit words, and the kernel did not read the firmware's NUMA tables. This milestone is the first step of item 7: the kernel starts, interrupts and shoots down 256 logical CPUs and reports the NUMA topology. Per-CPU run queues and serving system calls, IPC and revocation on the CPU that runs the task follow in later milestones.

## CPU slots and CPU sets

- `acpi::MAX_PROCESSORS` and `smp::MAX_CPUS` are 256, the ceiling of ADR 0098. A CPU slot is a dense index: the BSP is slot 0 and the APs take the next indices in loader order. APIC IDs stay 32-bit x2APIC identifiers and are never bit positions.
- `smp::CpuMask` is a set of slots with one bit for every slot the topology can hold, four 64-bit words. `smp::AtomicCpuMask` is the shared form. Adding or removing a slot is one atomic operation on its word, so pins, idle announcements and producers that take an idle CPU keep their single-bit protocols. A load reads the words one by one. It is a snapshot of each word, which is all the existing callers need: the residency gate, not the mask, authorizes edits and retirement ([ADR 0077](0077-address-space-residency.md)).
- `Residency` keeps its pin count and lifecycle states in the low half of a 32-bit word and the execution owner's slot plus one in the high half. A 16-bit word with byte fields could not hold 256 pins or owner 256.
- The idle set, the root pins, the slots that ran an AP task, the AP interrupt probe and the shootdown acknowledgements use these sets. A host test pins every one of 256 slots, and eight threads take each of 256 idle CPUs exactly once.

## x2APIC

- The kernel's Limine multiprocessor request sets flag bit 0, which asks the loader to enable x2APIC mode where the CPU has it. A CPU without x2APIC stays in xAPIC mode, which every earlier scenario uses.
- `lapic::enabled_mode` reads `IA32_APIC_BASE` and returns `Mode::Xapic(base)` or `Mode::X2apic`. The BSP takes its own mode before it builds the private root and maps the xAPIC page only in xAPIC mode. In `ap::launch` it records the mode once, before it releases any AP. Each AP enables its receiver only if its own mode equals the BSP's, so every ready CPU uses one access method. `ap::this_apic` builds the local APIC accessor from the recorded mode.
- `LocalApic` reaches the same registers through MSR `0x800 + offset / 16` in x2APIC mode. A fixed IPI is one write of the 64-bit ICR, MSR `0x830`, with the 32-bit destination in the high half. That ICR has no delivery status, so only the xAPIC path waits for delivery. The x2APIC path refuses destination `0xffff_ffff`, the broadcast ID, as the xAPIC path refuses `0xff`. The interrupt handlers acknowledge through the same accessor, which the AP's event slot records as an xAPIC address or as MSR access.
- Vectors, the one-shot timer, the STI;HLT idle window and the shootdown mailbox are unchanged. [ADR 0075](0075-apic-interrupts.md) describes them.

## AP stacks from frames

The AP stacks were a static reservation of 63 slots in the kernel image, 32 KiB each. With 255 slots the image's zero-filled data grew to 8 MiB, and Limine stopped with `High memory allocator: Out of memory` in a 128 MiB guest. AP stacks now live at `paging::AP_STACK_ADDRESS`, `0xffff_fc80_0000_0000`, a top-level entry that task roots share with the rest of the kernel half. Each AP has a 32 KiB slot: a guard page, the 16 KiB kernel stack, a guard page and the 8 KiB emergency stack used by IST entries. The private root maps only the stack pages of the APs the loader reported, from frames it allocates when it is built, and leaves every guard page absent. A machine with 256 CPUs uses 6 MiB for them and a machine with one CPU uses none. The frames are never returned, like the slots.

The loader root does not map these stacks. An AP still enters with the loader's stack, installs its descriptors and switches. The switch loads RSP and then CR3 with no memory access between the two instructions, and interrupts stay masked. `x86::enter_address_space` now requires the stack in the new address space only. Nothing else changes in the AP's guard checks.

## One wakeup per queued task

[ADR 0081](0081-cross-cpu-run-queue.md) specifies that a producer wakes one idle CPU after it queues a task. The code woke every announced CPU. With 255 idle APs each push sent up to 255 IPIs, and the system-call probe took 72 s on TCG. `wake_idle` now wakes one announced CPU for each task queued, or fewer if fewer are idle. The BSP wakes as many CPUs as tasks when it releases a batch. A woken CPU checks its mailbox and the queue before it halts again, so the announce-and-check argument of ADR 0081 is unchanged. The boot of 256 vCPUs reached the prompt in 23.5 s instead of 98.5 s.

## NUMA topology

- `acpi::discover` also locates the SRAT and the SLIT. NUMA results are separate from the processor inventory: `Topology::numa` holds the topology or the reason for its absence, and no SRAT or SLIT error hides a usable processor inventory. A second SRAT or SLIT makes NUMA ambiguous, not the CPUs.
- SRAT processor affinity entries, both the local APIC form (type 0) and the x2APIC form (type 2), assign an enabled processor to a proximity domain. Entries that are disabled or name an APIC ID outside the enabled MADT inventory are skipped, because firmware lists processors it does not enable. An enabled processor without an entry, or with two, rejects the SRAT. Enabled memory affinity entries (type 1) give non-empty, non-overlapping ranges, with a hot-pluggable flag.
- Proximity domains are 32-bit firmware numbers. Nodes are dense indices in the order the SRAT first names a domain, up to `acpi::MAX_NODES` (16, twice ADR 0098's 8), with up to `acpi::MAX_MEMORY_RANGES` (64) ranges.
- SLIT localities are proximity domains. The kernel maps them to nodes. It requires 10 for a node's distance to itself and at least 10 to another node, and a matrix that covers every domain in use.
- The boot log and the `cpus` command print one summary line and one line per node, with its proximity domain, enabled CPUs, present memory and distances. A machine without an SRAT reports `NUMA topology: not described (no SRAT).`
- The topology is reported, not yet used. Per-node frame pools and placement preferences, rule 5 of ADR 0098, come later.

## Checks

- `cargo xtask test-cpu-scale` boots 256 vCPUs with `-cpu qemu64,x2apic=on` in two NUMA nodes of 128 CPUs and 128 MiB each, with SLIT distance 21. The CPUs have APIC IDs 0 to 255, so ID 255 needs x2APIC. The harness checks the full inventory and the NUMA lines in the boot log and in `cpus`, 255 parked APs on distinct stacks, x2APIC mode, two wake and timer rounds on every AP, a shootdown that all 255 APs acknowledge, and the residency, user dispatch, run queue and system-call probes. It then runs the task demo. A second boot runs 16 x2APIC vCPUs without an SRAT. `cargo xtask test` runs it after the topology scenario.
- The one-, four- and eight-vCPU guests of `cargo xtask test-cpu-topology` use QEMU's default CPU, which has no x2APIC. They now also check `AP interrupts: xAPIC mode.` and the missing SRAT.
- Host tests cover a full inventory of 256 x2APIC processors and the overflow, matching it against a reversed handoff, SRAT parsing with sparse domains, both processor forms, disabled and absent entries and hot-pluggable memory, SLIT mapping, eleven malformed NUMA tables that leave the inventory usable, duplicate tables, the node bound, and the CPU sets.

## Consequences

- The kernel starts and interrupts every CPU of the server class. The BSP still schedules every ordinary task, and only the startup probes run user slices on APs. Per-CPU run queues are the next step of item 7.
- The probes keep their small task table: the run-queue and system-call probes start one task per CPU, up to eight.
- The MADT, SRAT and handoff checks compare entries pairwise. They run once at boot, at most 256 by 256 comparisons.
- `MAX_NODES`, `MAX_MEMORY_RANGES` and the 256-slot sets bound fixed boot-time records, sized by ADR 0098's ceiling. A larger machine is refused, as before, with `TooManyProcessors`.
