# Milestone 106 — Heap quotas acceptance

Built on `main` at `7194a5f`. [ADR 0106](../adr/0106-heap-quotas.md) replaces the per-task 16-page heap constant with the domain's frame quota. The heap moves to a 1 GiB region at `user::HEAP_BASE`, and its page tables are allocated on demand and charged with its pages.

## Criteria

| Criterion | Evidence |
| --- | --- |
| No per-task constant bounds a heap. | `user::HEAP_MAX_PAGES` is gone. In `run tenants` a tenant limited to 1024 frames grows its task's heap a page at a time: `Tenants: the grower's heap reached 1009 pages and 3 tables in 1024 of 1024 frames.` It stops with over limit (39), not bad argument. |
| Heap tables are admitted and charged. | Growth admits `heap_growth`, the pages plus the directory and leaves they add, and the kernel asserts that a successful growth gained exactly the admitted frames. In `run domains` tenant C grows to 17 frames: 10 for its task, a table, a record, 3 heap pages and 2 heap tables. |
| Teardown returns the heap. | Retirement releases the heap's pages and tables first. The reclaim count includes them, and the kernel asserts it against the task's charge. `Domain destroy: id=2 domains=1 tasks=1 frames=1024`, then `Tenants: the grower's teardown returned 1025 frames; the root holds 11 again.` |
| Shrinking returns tables. | The shell probe shrinks and regrows the heap at `HEAP_BASE`. A task that exits or faults with one heap page reclaims 15 frames. A task whose heap is empty reclaims 12, its directory and leaf included. |
| The ELF loader keeps the heap region free. | Host tests `rejects_segments_in_the_heap_region` and `places_the_shared_window_above_the_stack_outside_segments`. |
| Preserve earlier behavior. | Every console, desktop, domain, storage, network and SMP scenario passes with the new frame counts. |

## Reproduce

- `cargo xtask test-tenants` runs the scale scenario and the heap quota phase twice in one boot. The serial log is in `target/genesis/serial-console-domains-probe.tenants.serial`.
- `cargo xtask test-domains` and `cargo xtask test-shell` cover the table counts and the heap probe.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS 27.2.1 arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM unless stated.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 194 host tests and every QEMU scenario passed. One earlier full run failed once in the second `run domains` of its boot, and that serial log was lost. Thirteen separate `cargo xtask test-domains` runs then passed. Two supervisor waits for a child, which allowed only 1000 yields, now allow 100000 like the other phases. The full run that followed passed. |
| `cargo xtask test-tenants` | Exit 0, QEMU exit status 59 after two runs, each ending with the grower's 1009 pages and 1025 returned frames. The command took 4.4 s of wall time with the image already built. |
| Mutations | Three mutations were caught. When admission ignored the heap's tables, `cargo xtask test-domains` stopped with the kernel panic `heap growth took frames its domain did not admit`. Before that assertion existed, this mutation survived, which is why the assertion was added. When the empty heap's directory was never released, `cargo xtask test-domains` failed: the kernel's final check that every frame it expected back had returned panicked when the domain program ended. With the old 16-page cap restored, the grower stopped at 16 pages and the scale scenario failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The per-task ELF budget of 64 load pages remains. It is the last per-task constant of roadmap item 6. The user runtime's bitmap allocator keeps its own 16-page arena.
