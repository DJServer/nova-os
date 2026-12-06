# ADR 0089 — Whole console writes from user tasks

User tasks print through vector 0x83, one byte per call. The kernel serves each call in an interrupt gate, but a timer interrupt between two calls can switch to another task, and the kernel's own reports can then enter the middle of a line. The Milestone 088 integration run hit this once: the parent shell's `Task wait: id=13 blocked` landed between `Heap ` and `allocator OK`, and the harness did not find the program's line. Application processors already assemble whole lines in the kernel ([ADR 0082](0082-ap-system-calls.md)), but tasks on the BSP did not. This milestone lets a task print a whole piece of text in one call.

## Call

Task-control operation 52 prints text from the caller's own stack. RDI holds the address and RSI the length, from 1 to 256 bytes. The call follows the console permission of vector 0x83 and returns denied (1) for a task without it.

- **Validation first.** The kernel copies the bytes from the private stack page and checks every byte against the rules of vector 0x83: printable ASCII or LF. A range outside that page or a bad length returns bad argument (12), and a rejected byte returns the new status console invalid byte (38). Either prints nothing. The shell's Backspace echo stays on vector 0x83.
- **One piece.** The kernel then prints every byte on COM1 and the screen console before it returns, with LF as CR LF. Task-control calls run in an interrupt gate that masks interrupts on the BSP, which owns both devices, so no timer switch, kernel report or other task's output can enter the piece.
- **Result.** Success returns the byte count in RDX. An output error returns console error (7) after the bytes printed so far.

Application processors deny task control except yield ([ADR 0082](0082-ap-system-calls.md)), so operation 52 returns denied there. Builds without the serial console do not serve it.

## Library

`nova_user::console::write` splits text into pieces of up to 256 bytes, copies each piece to the stack and prints it with operation 52. It falls back to vector 0x83 byte by byte when the call is denied or unknown, as on an application processor, and when the kernel reports bad argument. That happens for programs such as `https.elf` that switch to a larger stack of their own, because the kernel reads text only from the task's stack page. A piece with a rejected byte returns the invalid-byte error and prints nothing. Before this milestone the bytes before the rejected one were printed.

The first version of the library treated bad argument as a rejected byte. The HTTPS guest of `cargo xtask test` then lost `HTTPS: server certificate rejected.`, because `https.elf` prints from its own stack. The separate status keeps the two cases apart.

`Console`, the `core::fmt::Write` adapter, now formats a whole `write!` or `writeln!` into a 256-byte buffer before printing, so a formatted line of up to 256 bytes is one piece. Longer output is printed in consecutive pieces, which other output can separate.

Programs written in assembly, such as the shell, and programs that print from outside the stack page still print byte by byte. Their lines can still be split.

## Test

`cargo xtask test-shell` runs the shell guest of `cargo xtask test` alone. The guest now also runs `fault.elf lines`, which prints 64 lines of 69 characters with `writeln!` and then writes a piece with a rejected byte:

- Every line must arrive whole, and the kernel's `Task wait`, `Task child` and exit reports during the run must start their own lines.
- None of the rejected piece may appear. This check fails deterministically when text goes byte by byte. The line check alone does not: the screen console scrolls on each newline for longer than it draws a line, so the timer interrupt almost always arrives at a line boundary, which is also why the original failure was rare.
