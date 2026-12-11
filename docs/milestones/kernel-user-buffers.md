# Kernel acceptance — System call buffers anywhere in user memory

[User buffer decision](../adr/kernel-user-buffers.md)

| Criterion | Verification |
| --- | --- |
| The range arithmetic is exact. | Host tests in `tests/tests/user_range.rs` refuse ranges past `elf::USER_END` and overflowing ones, and split a range at page boundaries without gaps or overlap. |
| A heap buffer works. | In the probe image, Files reads the first 256 bytes of `/boot/desktop.elf` into a heap buffer that crosses a page boundary. The bytes must equal a read into the stack, and the buffer must lie at or above `user::HEAP_BASE`. |
| Inaccessible buffers are refused before the call acts. | Files asks for a VFS read into its own code, into a range that starts in the stack guard page and into a kernel address. Each call must return status 12, and a following read on the same handle must still return the ELF magic at offset zero. |
| Every converted call keeps working. | The full `cargo xtask test` exercises the converted VFS, legacy file, listing, UDP, TCP, package, staging, disk launch and console write calls through their existing guests. |
| User wrappers copy no more. | `Handle::read`, `next` and `write` and every path call pass the caller's own buffer. Only rename still assembles its two paths into one packet. |

## Reproduce

- `cargo test --locked -p nova-tests --test user_range`
- `cargo xtask test-files`. The serial log reports `Files: heap buffer across a page read; code, guard and kernel buffers refused.`
- `cargo xtask test`

## Observed results

2026-12-11, macOS arm64, Rust 1.100.1 and QEMU 11.1.4. The guests used x86-64 Q35 under TCG with UEFI and 128 MiB RAM.

- All 307 host tests passed, including the 3 range tests. `cargo xtask check` passed with Clippy.
- `cargo xtask test-files` passed, and the Files probe reported the heap read across a page and the three refusals.
- The full `cargo xtask test` passed in 871 s with 598 verification lines and exit status 0. It covered the converted calls through their existing guests: VFS, legacy saved files, UDP, TCP, repository staging, package control, disk launch and console writes.
- The cost of the page walk was not measured.
