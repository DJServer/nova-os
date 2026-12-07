# ADR 0107 — Zero-filled image memory bounded by domain quotas

Roadmap item 6 asks for the per-task ELF and heap constants to be replaced with domain quotas. [ADR 0106](0106-heap-quotas.md) replaced the heap constant. The ELF constant remains. Since [ADR 0030](0030-multi-page-user-elf.md), every image could occupy at most 64 pages of memory, `elf::MAX_LOAD_PAGES`, BSS and page rounding included. The constant sized the task's fixed frame array, so a program with 1 MiB of zero-filled data could not load anywhere, whatever its domain could hold. This milestone removes it.

## What the file bounds, and what the domain bounds

An image's memory is of two kinds:

- **Image pages.** These are the pages that hold file bytes or that the kernel shares from its template: every page of a read-only or executable segment, and the file-backed head of a writable segment. The file bounds them. An image is at most 320 KiB, `elf::MAX_FILE_SIZE`, and its segments cover disjoint file ranges, so its image pages are at most `MAX_FILE_SIZE / 4 KiB + MAX_SEGMENTS`, `elf::MAX_IMAGE_PAGES` (88). The loader rejects an image that needs more. This is a property of the file, not a quota on the task. A read-only or executable segment whose memory size passes its file bytes still counts every page, because its zero pages are shared from the template.
- **Zero tails.** These are a writable segment's pages beyond its file bytes, its BSS. They are private zero-filled frames of the task. No constant bounds them. They may extend a segment up to the heap region or the end of the lower 4 GiB, and the task's domain quota bounds them.

`Segment::image_pages`, `Segment::zero_pages` and `Segment::zero_base` divide each segment. A segment's memory size must lie below 4 GiB, and its pages must still avoid the stack, its guard and the heap region.

## Zero tails in the address space

The kernel maps zero tails as it maps the heap ([ADR 0106](0106-heap-quotas.md)). Only page table entries record their frames:

- **Listed tables.** The task's fixed frame array still lists the root, the PDPT, the directories and leaves it needs, the private image pages and the stack. Each segment now adds three leaves: those of its first page, its last image page and its last page. The image pages are shorter than a leaf span, so the first two cover them. `MAX_LEAVES` becomes `3 * MAX_SEGMENTS + 1`.
- **Every directory is listed.** A segment may not overlap the heap region, the third directory, so it lies within the lowest two directories or within the fourth. Each directory it spans therefore holds one of its listed leaves.
- **Owned leaves.** When the address space is built, after its listed tables, `ZeroTails::map` maps every zero tail one page at a time. A leaf that no listed table provides is allocated zeroed. Its directory entry carries `OWNED_TABLE`, bit 9, a bit the CPU ignores. Such a leaf holds pages of one tail only and begins at a leaf boundary. A tail that begins inside a leaf begins in the leaf of its segment's last image page or first page, which is listed.
- **Release.** Retirement releases the heap, then the zero tails, last page first, then the listed frames. An owned leaf is released when its first page goes. Every page and table is scrubbed before it returns. If a frame is missing while the space is built, what was mapped is released the same way and the spawn fails with no memory.

The template computes the frames the zero tails take before it allocates any frame: their pages and every leaf they cover that is not listed. `TaskTemplate::owned_frames` counts them with the listed frames, and the build asserts that the tails took exactly that many. `TaskAddressSpace::unlisted_frames` counts the heap's frames and the tails' frames. They are part of `allocated_frames`, which a domain is charged, and of the reclaim count, which the kernel checks against the charge. A domain spawn is therefore admitted for the whole image.

The fixed frame array is now sized by `MAX_IMAGE_PAGES` and the larger leaf bound: 120 entries instead of 88. The compile-time check that four such arrays fit the allocator's inline recycled pool is removed. Since [ADR 0102](0102-frame-recycling.md) the pool's storage holds every usable frame, and the kernel attaches it at boot, before the first task.

## Checks

- `nova-bss` is a program with 4 MiB of BSS, linked with the general layout. Its data segment holds one file-backed page and 1024 zero-filled pages from 0x4200_0000. The tail crosses into a leaf that holds only its pages. `cargo xtask test-zero-filled` stores it on a data disk and runs it with `run-disk bss.elf`. The program reads every page as zero, writes each page and reads the values back. The task then returns 1039 frames: 14 listed, 1024 tail pages and one owned leaf. Before this milestone the loader rejected the image.
- The shell and the general fault probe each have one zero-filled page, which is now a zero tail. Their frame counts do not change.
- Host tests cover a writable segment whose zero tail reaches the heap region and is accepted, one page more, which is rejected, and an image whose text passes the image budget.

## Consequences

- No per-task constant bounds a task's memory. The heap and zero-filled image memory are bounded by the domain's frames. Image pages are bounded by the 320 KiB file, which is a limit of the image formats and the boot module buffers.
- Roadmap item 6 is complete on QEMU. Its reference-server run waits for the reference hardware, item 16.
- A child's address space is still built before its domain admits it, and an address space that is refused returns at once. Domain spawns start only from the supervisor's own image, so a tenant cannot choose a larger one. Admitting before building is left for the resource manager, which will start tenant workloads from packages.
