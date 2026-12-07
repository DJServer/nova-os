# Milestone 101 — Buffer records acceptance

Built on `main` at `a68f19f`. [ADR 0101](../adr/0101-buffer-records.md) is the third part of roadmap item 6, kernel object scale. It moves each shared buffer's record, grants included, into kernel object memory, following [ADR 0099](../adr/0099-kernel-object-memory.md) and [ADR 0100](../adr/0100-capability-tables.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Buffer records come from frames charged to their domain. | Each buffer's record is a kernel object page, and the creator's domain is charged one frame for it beside the buffer's pages. The two-page buffer raised the root from 11 to 14 frames. The usage cross-check counts each buffer's pages plus one. |
| A program holds more buffers than the old table of two. | The domain supervisor held seven buffers at once in 26 frames and returned to 14 when six were destroyed. The `buffers` supervisor held five buffers, and its 16-page window refused a sixth with no memory (4) where the table used to refuse a third with busy (3). The table holds 512 records. |
| Admission and failure cover the record. | Create admits one buffer, then the pages and the record frame, before it allocates. When no record entry or frame is left, the owner's mapping and the frames are returned and nothing is charged. A buffer was still refused with no memory (4) while only the victim's guarantee was free. |
| Destruction and retirement return the record. | The buffer's frames return first, where the smoke check expects them, and the record page after them, scrubbed. Both domain runs ended with the root back at 11 frames, and the program-end check found every frame returned. |
| Record the object layout. | `nova_abi::objects` places domain records in pages 0 to 1023, capability tables in 1024 to 1535 and buffer records in 1536 to 2047. Host tests check that the ranges are disjoint, cover the 2048-page region and refuse a slot past their range, and that the 512-slot filled set fills, empties and reuses its lowest empty slot. |
| Preserve earlier behavior. | The Milestone 094 to 100 phases of `run domains` pass. The buffer grants, revocations, faults and scrubbed reuse of `run buffers` and the desktop's surface buffers are unchanged. Every other console, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo xtask test-cpu-topology` runs `run buffers` on one, four and eight vCPUs.
- `cargo test -p nova-tests --test objects` runs the layout and filled-set tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. The buffer phase printed `a 2-page buffer raised the root to 14 frames` and `the supervisor holds 7 buffers; their records raised the root to 26 frames`, then seven destroys. |
| `cargo xtask test`, three runs | The first run failed at `buffer supervisor did not complete`: the `buffers` program still expected a third buffer to be refused. With the window check in its place, `cargo xtask test-cpu-topology` printed creates of four pages at 0x417000, 0x41b000 and 0x41f000 with 4, 2 and 0 frames reused, their destroys and `Buffers completed.` The next run exposed an older race in the same program: the first worker was granted with its go flag already set, so a timer preemption between the grant and the second grant check let it exit, and that check returned not found (2) instead of busy (3). The flag is now set after the grant checks. The final run exited 0, with all 192 host tests and every QEMU scenario passing. |
| Mutations | Four mutations were caught. Without the record frame's charge, and with the cross-check ignoring record pages, the kernel stopped at its usage cross-check. With record pages never unmapped, the next create stopped at the assertion that an object page is unmapped. With the filled set counting trailing zero bits instead of trailing one bits to find an empty slot, the host test failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Grants stay inside their buffer's record, one per task slot, until tasks move to kernel object memory. Each task's shared window is still 16 pages, and a record takes a whole page. Mailboxes and tasks remain fixed tables, and the 64-tenant scenario waits for tasks.
