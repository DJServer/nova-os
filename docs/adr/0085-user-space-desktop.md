# ADR 0085 — User-space desktop with a display grant

[ADR 0084](0084-pointer-desktop-prototype.md) ran the desktop prototype inside the kernel at the boot prompt. The roadmap puts the display server in user space with bounded framebuffer and input access ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone moves the prototype into an ordinary user program and defines the grant the kernel gives it. The kernel `desktop` command is removed.

[ADR 0086](0086-client-surfaces.md) adds a boot-console desktop server with client surfaces. The shell path below is unchanged.

## Grant

- **Who.** The shell's `run-desktop <name> [args]` spawns a child with the display grant (operation 49, the layout of operation 10). It works like `run-net` and `run-tcp`. No other task can attach the display, and a child started with plain `run` is denied.
- **Attach.** The granted child calls display attach (operation 50). The kernel refuses with busy while another task holds the display. It refuses with platform unavailable without a framebuffer console, a keyboard or a layout that fits the grant. Otherwise the console suspends its screen output, the kernel maps the framebuffer into the child and returns the first pixel's address and the packed layout.
- **Input.** The holder reads one event per call (operation 51), or gets not found when none is pending. Keys arrive as bytes: printable ASCII, Carriage Return, Backspace and Escape (0x1b). Pointer packets arrive with signed X and Y movement in screen order and the button bits. Every other task is denied. The kernel resets the pointer decoder at attach, because the console discards mouse bytes.
- **End.** Exit, fault or cancellation ends the grant. Retirement scrubs the task's root and with it the only user mapping of the framebuffer. The console then takes the screen back and repaints its history. Text written to the console while the desktop ran, including the desktop's own reports, enters that history.

## Mapping

The kernel maps the framebuffer for user mode once at boot. It uses private page tables that only the display grant references. The tables are user-accessible, writable, never executable and uncached, like the kernel's own framebuffer mapping. They place the first framebuffer page at `DISPLAY_BASE`, 512 GiB. That address is the start of the second top-level entry, outside the lower 4 GiB where every ELF segment, stack, heap and shared-buffer window lives. The kernel owns the tables for its lifetime and accounts for them with the other boot page tables. Their size depends only on the framebuffer: one page directory and a leaf table per 2 MiB, up to 1 GiB.

Attaching writes that one top-level entry into the child's root. The write holds the root's edit gate from [ADR 0077](0077-address-space-residency.md) under the bootstrap root and requires the slot to be empty. The kernel then reloads the child's root before it returns. Detaching needs no edit: the root is scrubbed at retirement before any reuse, and the tables are never freed. The grant therefore allocates nothing and cannot fail for lack of memory.

The device memory has one user owner. The console no longer draws while a task holds the display. The kernel's mapping stays, but nothing writes through it until release. Ordinary tasks run only on the BSP, so no other CPU holds the child's root.

## Shared drawing code

The desktop model from ADR 0084 and its renderer now live in `nova_abi`, so the user program and host tests share them:

- `nova_abi::paint` holds the canvas trait, the bitmap font and a clipping adapter.
- `nova_abi::desktop::render` repaints a damage rectangle.
- `nova_abi::display` encodes input events and names the mapping address.
- `nova_abi::framebuffer::Layout` packs into one register: width, height and pitch in pixels in 16-bit fields, plus the three channel shifts.

The kernel console uses the same canvas trait and font. The user program `desktop.elf` implements the canvas with volatile writes to its mapping.

## Packaging

Console images without other RAM filesystem applications carry `desktop.elf` beside the shell and `hello.elf`, including the image from `cargo xtask console`. Images that already list four files keep them.

## Test

`cargo xtask test-desktop` boots that image and drives it through the QEMU monitor:

1. It clicks and moves the mouse at the boot prompt and types `run shell` with the PS/2 keyboard.
2. It checks that `run desktop.elf` prints `Display access denied.` without an attach.
3. It starts `run-desktop desktop.elf` and checks the attach at `0x8000000000`.
4. It repeats the drag, typing, raise and capture sequence of ADR 0084 with the same expectations.
5. It closes the desktop with Escape and checks the release and the repainted console.
