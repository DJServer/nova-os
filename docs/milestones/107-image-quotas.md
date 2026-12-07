# Milestone 107 — Image quotas acceptance

Built on `main` at `2ef1726`. [ADR 0107](../adr/0107-image-quotas.md) replaces the per-task 64-page ELF budget. The file size bounds only the image pages, those that hold file bytes or are shared. A writable segment's zero-filled tail is mapped from frames charged to the task's domain, and only page table entries record it.

## Criteria

| Criterion | Evidence |
| --- | --- |
| No per-task constant bounds image memory. | `elf::MAX_LOAD_PAGES` is gone. `elf::MAX_IMAGE_PAGES` (88) follows from the 320 KiB file size and counts only image pages. Host test `bounds_only_the_image_pages_of_a_writable_segment` accepts a writable segment whose zero tail reaches the heap region and rejects one page more. |
| A program larger than the former budget runs. | `nova-bss`, with 1025 pages in its data segment, starts from a data disk: `Zero-filled data: 1024 pages at 0x42000038 read zero and hold their values.` Before this milestone, the loader rejected it as an invalid executable. |
| Zero tails are counted and returned. | `Task 2 reclaim: ... frames=1039`: 14 listed frames, 1024 tail pages and the leaf that holds only them. The build asserts that the tails took the frames the template computed. Retirement asserts that none stays mapped. The reclaim count, which the kernel checks against a domain's charge, includes them. |
| Existing images are unchanged. | The shell and the general fault probe each have one zero-filled page, now a zero tail. Their frame counts and every console, desktop, domain, tenant, storage, network and SMP scenario pass unchanged. |

## Reproduce

- `cargo xtask test-zero-filled` stores `bss.elf` on a fresh data disk and runs it. The serial log is in `target/genesis/serial-console-probe.disk-bss.serial`. `cargo xtask test` runs it after the disk launch scenario.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-08, macOS 27.2.1 arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 195 host tests and every QEMU scenario passed, the zero-filled image scenario included. |
| `cargo xtask test-zero-filled` | Exit 0, QEMU exit status 59. The command took 16.5 s of wall time, the data disk preparation included. |
| Mutations | Four mutations were caught by `cargo xtask test-zero-filled`. With owned leaves left out of the template's count, the kernel panicked on the assertion that the tails took the computed frames. With owned leaves never released, the kernel panicked with `zero tail frames left mapped`. With the tails left out of the reclaim count, the harness found 1038 reclaimed frames instead of 1039. With the old budget, which counts every page, restored, the shell answered `Invalid executable.` |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Roadmap item 6 is complete on QEMU, and its reference-server run waits for item 16. A child's address space is still built before its domain admits it. Domain spawns start only from the supervisor's own image.
