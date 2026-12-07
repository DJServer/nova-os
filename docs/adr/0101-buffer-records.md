# ADR 0101 — Buffer records in kernel object memory

[ADR 0099](0099-kernel-object-memory.md) moved domain records into kernel object memory, and [ADR 0100](0100-capability-tables.md) moved capability tables there. Shared buffers ([ADR 0083](0083-revocable-shared-buffers.md)) were still a fixed table of two entries in the runtime, and each entry held the buffer's grants. A program could therefore keep no more than two buffers, however much memory its domain held. This milestone, the third part of roadmap item 6, moves each buffer's record, grants included, into kernel object memory and charges the record to the buffer's domain.

## Object layout

`nova_abi::objects` now records the layout of the 2048-page kernel object region, so that the host tests can check it:

| Pages | Objects |
| --- | --- |
| 0 to 1023 | Created domain records, one per domain slot (`MAX_DOMAINS`). |
| 1024 to 1535 | Capability tables, one per task slot (`TABLE_PAGES`). Four are used while tasks are a fixed table. The rest are reserved for task slots in object memory. |
| 1536 to 2047 | Buffer records, one per buffer entry (`MAX_BUFFERS`, 512). |

`domain_page`, `table_page` and `buffer_page` map a slot to its page and refuse a slot past its range. The kernel's object helpers map a page with a zeroed frame and unmap it with a scrubbed return, for every object kind. `Filled` is the set of filled slots that domain records and buffer records share. It finds the lowest empty slot and refuses to fill a filled slot or empty an empty one.

## Buffer records

A buffer's page holds the frame that backs it and the record: the owner's slot, the charged domain, the owner's mapping, the buffer's frames and one optional grant per task slot. An entry is filled from the record's insertion to its removal. The page is mapped before the entry is filled and unmapped after the entry is emptied, as for domain records.

Grants stay inside their buffer's record. A buffer can be granted once to each task slot, so the grants have no separate table. The Grants capacity of a program that shares buffers is 512 buffers times its two child slots. When tasks move to kernel object memory, a record's grants will need a list in place of one entry per task slot.

## Charges

A buffer costs its creator's domain one Buffers entry, its pages and one more frame for its record:

- **Create.** The domain must admit one buffer, then the pages and the record frame, before anything is allocated. The buffer's frames are allocated and mapped into the owner first, so that they reuse recycled frames first. The record page comes after them. If no entry or frame is left for the record, the owner's mapping is removed, the frames return scrubbed and nothing is charged. The serial report's `reused` count still names only the buffer's own frames.
- **Destroy and retirement.** Every grant is revoked and the owner's mapping removed, as before. The buffer's frames return first, so the smoke check finds them in the recycled pool, and the record page returns after them. The domain is uncharged the pages, the record frame and the entry.

The usage cross-check of ADR 0097 counts record pages. Below any domain, the frames held must equal the task frames, the table frames, each buffer's pages plus one, and one record frame per created domain.

## Test program

`domains.elf` changes in two ways:

1. The two-page buffer raises the root from 11 to 14 frames, its pages and its record.
2. A new phase creates six more one-page buffers, so the supervisor holds seven at once where the old table held two. The root holds seven buffers in 26 frames, two for each one-page buffer. Destroying the six returns the root to 14 frames.

The harness checks the numbers against each other and finds the first buffer's destruction report among the eight destroys. The `buffers` supervisor used to expect busy (3) for a third buffer. It now holds a two-page and a one-page buffer, adds three four-page buffers that fill its 16-page window, and expects no memory (4) for a fourth, then destroys them. The harness checks the three new creates and destroys, leaving their `reused` counts open because they depend on the recycled pool. Every other buffer report is unchanged, because `reused` and `frames` name only buffer frames. Host tests check that the object kinds take disjoint pages that cover the region, and that a 512-slot set fills, empties and reuses its lowest empty slot.

## Consequences

- A program's buffers are bounded by its domain's frames and Buffers quota, and by 512 records. Each task's shared window is still 16 pages. It is sized like the heap, and widening it waits for the change that replaces the per-task ELF and heap constants with domain quotas.
- A buffer costs one more frame. A record of a few hundred bytes takes a whole page. Packing several records into a page waits until a workload needs more than 512 buffers.
- Grants are bounded by their buffers and the task slots. Mailboxes and tasks remain fixed tables, and the 64-tenant scenario waits for tasks.
