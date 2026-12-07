# Milestone 102 — Frame recycling acceptance

Built on `main` at `ab01b5a`. [ADR 0102](../adr/0102-frame-recycling.md) removes the 416-entry bound on returned frames, which tearing down the 64 tenants of roadmap item 6 would pass, before tasks move to kernel object memory.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The recycled pool holds every usable frame. | The 128 MiB guest reported `Frame pool: 30624 returned frames, 59 storage pages` for its 30186 usable frames, and the 256 MiB guest `Frame pool: 63392 returned frames, 123 storage pages` for 62954. The harness checks the report on every boot against `recycled_storage_pages`. |
| Every frame fits back and is reissued in order. | The frame probe returned each frame as soon as it took it and reported `30186 frames, exhausted, 30104 returned and reissued` and `62954 frames, exhausted, 62808 returned and reissued`: every frame but the 21 table frames, the storage pages and the two frame-window frames. It checked that the frames came back highest first and that the allocator then stayed exhausted. |
| Reuse order is kept. | The inline part and the storage form one last-in, first-out stack. Every scenario that checks reused frames, the scrub of recycled frames or exact frame addresses passes unchanged. Host tests fill and drain a pool three times the inline size across the boundary and take frames from both sides of it in order. |
| The storage is sized from memory, not a build constant. | `recycled_storage_pages` gives one word per usable frame beyond the inline part, rounded up to pages. Host tests cover the boundary values, 128 MiB and 1 TiB. The storage pages are mapped in their own top-level slot and attached once; a second attachment is refused. |
| Preserve earlier behavior. | Every console, desktop, domain, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test` runs the frame probe first, on 128 MiB and 256 MiB guests. The serial logs are in `target/genesis/smoke.128.serial` and `target/genesis/smoke.256.serial`.
- `cargo test -p nova-tests --test memory` runs the allocator tests.
- `cargo xtask check` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM unless stated.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 194 host tests and every QEMU scenario passed, the frame probe on both memory sizes included. |
| Mutations | Three mutations were caught. Without the storage attached, the pool reported 416 frames and the probe stopped at `recycled pool full`. With storage positions written to the wrong word, the host test of the extended pool failed. With storage pages rounded down, the host tests of the storage arithmetic and the extended pool failed. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The storage is sized at boot and does not grow with memory added later. Per-node pools wait for NUMA work. Tasks, task-bound grants and mailboxes remain fixed tables, and the 64-tenant scenario waits for them.
