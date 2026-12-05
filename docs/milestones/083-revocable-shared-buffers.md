# Milestone 083 — Revocable shared buffers acceptance

Built on `main` at `024d7dd2bf44bcd06c73a4c78c3f3caf83ee8ff0`. [ADR 0083](../adr/0083-revocable-shared-buffers.md) defines buffer ownership, grants, the shared window and revocation.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A supervisor shares memory with a child. | The read-write worker reads the supervisor's marker and writes its answer, which the supervisor reads back. |
| Rights are enforced by the page tables. | The read-only worker's first write faults with error 0x7 at the buffer's start flag. |
| Revocation removes a mapping that a running worker uses. | After the worker sets its start flag, revoke and destroy each fault it with error 0x4 on its next read of the go flag. A second revoke or destroy returns not found. |
| Stale access faults only the worker. | Every worker fault ends in `Task child: id=N faulted`. The supervisor continues, and the health service is still scheduled before the supervisor exits. |
| Frames return scrubbed, and only after the last mapping is gone. | Destroy, and the supervisor's exit, revoke every remaining grant before freeing frames. The next buffer reuses both frames and reads zero. The runtime's returned-frame check passes at the end of every program. |
| Owner exit revokes outstanding grants. | The supervisor exits while the fifth worker spins on the buffer. Retirement prints `revoked=1 frames=2` before cancelling the worker. |
| Only the supervisor manages buffers. | Workers get denied for create and destroy. An invalid size or rights value returns bad argument. A second grant to the same child returns busy. An unknown buffer, a finished child or a third buffer returns not found or busy. |
| The window stays outside the image and the heap. | Host tests place the window after the heap and skip ranges that overlap ELF segments. They also check rights, sizes and first-fit reservation. |
| Preserve earlier behavior. | Heap growth and shrinking share the new leaf editor. The general ELF heap resize, the heap demo and every earlier console and SMP scenario pass. |

## Reproduce

- `cargo test --locked -p nova-tests --test buffers --test elf` runs the host tests.
- `cargo xtask test-cpu-topology` runs `buffers` on one, four and eight vCPUs. Results are in `target/genesis/serial-console-probe.cpu-topology-{1,4,8}.serial`.
- `cargo xtask test` also runs `buffers` in the console acceptance guest.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-06, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo test --locked -p nova-tests --test buffers --test elf` | Exit 0. Four buffer tests and seven ELF tests passed. |
| `cargo xtask test-cpu-topology`, twice on the final code and twice before the smoke reuse check | Exit 0 each time. The one-, four- and eight-vCPU guests printed the same buffer sequence, ending with `Buffer destroy: address=0x414000 revoked=1 frames=2` before `Task cancel: id=7`. Supervisor and workers map the buffer at 0x414000. Timer preemption sometimes ran a revoked worker into its fault before the supervisor's wait. |
| `cargo xtask test` | Exit 0. All 134 host tests and 81 QEMU scenarios passed, `buffers` among them in the console acceptance guest. An earlier run caught a defect in the shared leaf editor: heap growth mapped all sixteen heap entries. The general ELF heap-resize guest exited 99, and the editor now takes exactly one address per page. |
| Mutations | Without scrubbing freed buffer frames, the smoke kernel's reuse check panicked. With revoke leaving the mapping in place, the revoked worker kept running and the guest never returned to the prompt. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Only the `buffers` supervisor owns buffers, with at most two buffers of four pages, and grants go only to its own children. Ordinary tasks still run only on the BSP, so revocation needs no shootdown yet. Passing buffers between siblings, display-server surfaces, input rights and cross-CPU revocation remain open.
