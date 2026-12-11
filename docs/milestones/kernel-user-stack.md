# Kernel acceptance — Larger user stacks

[User stack decision](../adr/kernel-user-stack.md)

| Criterion | Verification |
| --- | --- |
| The note is parsed strictly. | Host tests in `tests/tests/elf.rs` read 1 page without a note or with an empty `PT_NOTE`, and 1, 1, 1, 2 and 16 pages for 0, 1, 4096, 4097 and 65536 bytes. They accept `MAX_STACK_PAGES` and refuse one byte more. They skip a GNU note and refuse a duplicate, truncated, wrongly sized or oversized note. |
| The reserved range is enforced. | Host tests refuse a segment at the guard, at the stack's top page and in the last window page, and accept one at `RESERVED_END`. The window is at `STACK_TOP`. |
| A larger stack works. | In the probe image Files fills and checks 48 KiB of its 64 KiB stack. A VFS read into the 8 bytes that start 4 bytes below the stack is refused with status 12. |
| Default tasks are unchanged. | The full `cargo xtask test` keeps every frame-count assertion, the tenant quotas and the shared-buffer scenarios unchanged. |
| SDK programs get the note. | The `cargo xtask sdk-init` example links with a 28-byte `NovaOS` note for 65536 bytes, and `cargo xtask test-desktop-sdk` runs it. |

## Reproduce

- `cargo test --locked -p nova-tests --test elf`
- `cargo xtask test-files` reports `Files: 48 KiB of stack in use.`
- `cargo xtask test-desktop-sdk`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy.
- 309 host tests passed, among them the new note and reserved-range tests.
- `cargo xtask test-files` passed and printed `Files: 48 KiB of stack in use.`. The tasks started with `stack=0x5e0000`.
- `cargo xtask test-desktop-sdk` passed. The generated SDK example carried the 28-byte stack note for 65536 bytes.
- The full `cargo xtask test` exited 0 in 895 s with 598 verification lines, without a frame-count assertion changed.
