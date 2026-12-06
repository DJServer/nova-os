# Milestone 089 — Whole console writes from user tasks acceptance

Built on `main` at `178042025d629e94a5cf6d20fc3b3031ae3af004`. [ADR 0089](../adr/0089-whole-console-writes.md) defines task-control operation 52, the library changes and the test.

## Criteria

| Criterion | Evidence |
| --- | --- |
| A task can print a whole piece of text in one call. | Operation 52 copies up to 256 bytes from the caller's stack and prints them in one interrupt gate. `fault.elf lines` prints 64 lines of 69 characters with `writeln!`, and each arrives whole. |
| Kernel reports cannot split a line. | The parent's `Task wait: id=15 blocked` arrived before the first line in one run and between `Line 03` and `Line 04` in another, and the exit and child reports followed the last line. The harness requires each of these reports to start its own line. |
| The kernel validates before printing. | The probe's piece `Unprinted prefix` with a rejected byte returns the invalid-byte error and none of it appears on the console. Printing each byte before checking it showed the prefix and failed the guest. |
| The library uses the call. | With the library printing byte by byte, the guest showed `Unprinted prefixInvalid text was refused whole.` and failed. |
| Permissions and other paths are unchanged. | The call follows the console permission of vector 0x83. Application processors deny it, and the AP console guests, which print byte by byte through vector 0x83, still pass. `https.elf` prints from its own stack, gets bad argument and falls back to bytes: the HTTPS guest still finds `HTTPS: server certificate rejected.`. |
| Preserve earlier behavior. | Every console, desktop, storage, network and SMP scenario passes. |

## Reproduce

- `cargo xtask test-shell` runs the shell guest with the line probe. The serial log is in `target/genesis/serial-console-probe.shell.serial`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-shell`, twice alone and once within `cargo xtask test` on the final code | Exit 0 each time, and QEMU exited 59 after `halt`. All 64 lines arrived whole and `Unprinted` never appeared. |
| `cargo xtask test` | Exit 0. All 157 host tests and 82 QEMU scenarios passed. The first integration run, with an earlier library that treated bad argument as a rejected byte, failed the HTTPS guest because `https.elf` printed nothing from its own stack. That led to the separate status 38 and the fallback. |
| Mutations | Printing byte by byte in the library, and printing each byte before validating it in the kernel, both failed the guest with `a rejected console write printed part of its text`. Byte-by-byte printing passed the whole-line check in three runs out of three: the screen console's scroll on each newline outlasts the line, so the timer almost always fires at a line boundary. That check is a regression net, and the rejected piece is the deterministic test. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

Pieces longer than 256 bytes, consecutive `write!` calls that build one line, programs written in assembly, such as the shell, and programs that print from a stack outside the task stack page, such as `https.elf`, can still be split by other output. Kernel reports are still printed as they happen, so a report can follow any piece. The call is available on the BSP only.
