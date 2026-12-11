# Kernel acceptance — Standard input for Terminal programs, and a guarded kernel stack

[Terminal input decision](../adr/kernel-terminal-input.md)

| Criterion | Verification |
| --- | --- |
| A program run from the Terminal reads typed lines. | `test-desktop`: `hello read` in the probe image's Terminal answers `abc` with `got: abc` and exits on `quit` with `bye`. The kernel reports 9 input bytes and 13 output bytes, and a screenshot shows the five rows. |
| Only such a program has a standard input, and only its parent writes it. | The probe image's hello checks that input writes and input closes are denied to it, as other parent calls are. A task without an input ring gets `TASK_DENIED` from a read. |
| A kernel stack overflow faults instead of corrupting data. | With a 128 KiB stack the guard stopped the kernel at `run shell` with `FAULT: vector=8`. Before the guard, a 64 KiB stack let the desktop scenario fail with corrupt allocator counters. |
| The stack has room. | The serial log reports the peak after each program. |
| Behaviour elsewhere is unchanged. | The full `cargo xtask test`. |

## Reproduce

- `cargo xtask test-desktop`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 313 host tests passed.
- `hello read` reported `Task output: id=7 bytes=13 waits=0 input=9`, and the screenshot showed the expected rows.
- The full `cargo xtask test` exited 0 in 871 s with 602 verification lines. The deepest kernel stack use any of its serial logs reported was 163,680 of 262,144 bytes.
