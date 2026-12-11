# Kernel decision — Standard input for Terminal programs, and a guarded kernel stack

## Context

Since the [session parents decision](kernel-session-parents.md), the desktop Terminal runs programs and shows their output, but a program could not read what the user types. Programs that ask a question, filter text or run an interactive loop need a standard input.

While this was being built, the eighth desktop window and then a shell spawn failed with `TASK_NO_MEMORY`, and the frame allocator's counters read as garbage. Each failure moved when the kernel image changed size. The BSP's 64 KiB kernel stack was a plain array in `.bss`, with no guard page, and it overflowed into the kernel data below it. With a 256 KiB stack, the kernel measured a peak of 163,640 bytes in the desktop scenarios. The task runtime `Runtime` is 55,456 bytes: task records 16,896, programs and templates 14,896, storage 10,280, IPC waiters 2,816, children 2,672 and smaller parts. Starting and retiring a program builds it and moves it by value through the stack, so several copies are live at once. The overflow predates this work. Earlier slices only shifted what it overwrote.

## Decision

**Standard input.** Each program of a nested parent gets an input ring of `CHILD_INPUT_BYTES` (1 KiB) next to its output ring. Its parent writes it with `TASK_WRITE_INPUT` (84), which returns how many bytes fit, possibly zero, and ends it with `TASK_CLOSE_INPUT` (85). The program reads it with `TASK_READ_INPUT` (86), wrapped by `nova_user::console::read`. A read that finds the ring empty and open waits like a full output write: the kernel moves RIP back to the `int` instruction and runs another task. A read at the closed and empty end returns zero. A task without an input ring gets `TASK_DENIED`. Both rings live in one kernel static, which only the code holding the runtime lock reaches.

The Terminal works like a line-mode terminal. While a program runs, the input line has no prompt. Enter echoes the line into the transcript and queues it, with a newline, for the program's input. The Terminal passes queued bytes on as the ring has room. Escape still stops the program. The kernel's collection report gains the input byte count: `Task output: id=N bytes=B waits=W input=I`.

**Kernel stack.** The BSP's kernel stack moves out of `.bss` into its own linker section of 256 KiB, above a guard page that the kernel's page tables leave unmapped, like the double-fault stack's. An overflow now faults: the first run with a 128 KiB stack stopped at `run shell` with `FAULT: vector=8`, instead of corrupting data. At boot the kernel fills the unused stack with a pattern. After each program it reports on the serial line only `Kernel stack: peak P of 262144 bytes`, the deepest use so far. The functions with kilobyte buffers in the child stream calls are not inlined, so their buffers do not enlarge their callers' frames.

## Consequences

A program run from the Terminal can read typed lines and see the end of its input. The tests check it with a probe program that answers each line.

The kernel stack costs 192 KiB more memory, and the guard turns any future overflow into a visible fault. The measured peak leaves about 96 KiB spare. Building the runtime in place instead of moving it through the stack would cut most of that peak, and is left as follow-up work.

Limits:

- No key closes the input yet: the Terminal does not send end of input. Ctrl+D comes with the keyboard's Ctrl support.
- Input is line by line, with echo by the Terminal. There is no raw mode, and a program cannot turn echo off.
- A waiting read retries after other tasks run, like a full output write.
- The guard covers the BSP's stack only. Each AP keeps its own stack.
