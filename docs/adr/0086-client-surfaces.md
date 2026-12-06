# ADR 0086 — Client surfaces in shared buffers

[ADR 0085](0085-user-space-desktop.md) moved the desktop into a user program, but the program still draws every window itself. The roadmap asks for client applications that draw into surfaces in shared buffers and hand frames to the display server ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone adds that path: two client tasks render into revocable shared buffers from [ADR 0083](0083-revocable-shared-buffers.md), and the server composites their frames into its windows and routes keys by focus.

## Program

The boot console command `run desktop` starts `desktop.elf` from the RAM filesystem as a new top-level program, the desktop program. It is listed only when the image carries `desktop.elf`. The kernel gives the program's parent task four rights that no other top-level program combines:

- **Display.** The parent may attach the display and read input (operations 50 and 51). Its children are denied, so only the server reaches the framebuffer and the input stream.
- **Buffers.** The parent may create, grant, revoke and destroy shared buffers (operations 44–47), and its children may query their grants (48), like the `buffers` supervisor.
- **Clients.** The parent may spawn children only with arguments (operation 10), only from executable 0, which is `desktop.elf` itself, and up to the child table's capacity. Display spawn and the legacy spawn are denied.
- **Yield.** The parent and its children may yield (operation 2), so an idle server or client gives the CPU to the others. The kernel does not log the server's yields.

The console reports the parent's exit status like the shell's. `Desktop closed.` follows a zero status, and `Desktop finished with errors.` follows any other status or a fault. When the parent ends, its retirement destroys the buffers, which revokes the clients' mappings, releases the display and cancels the remaining clients, in that order and before any client runs again.

The shell's `run-desktop desktop.elf` keeps the behavior of ADR 0085. A shell child cannot create buffers, so the program finds buffer creation denied and keeps the typed text in its own windows.

## Surfaces

[ADR 0087](0087-client-events.md) versions this layout and replaces the key ring with an event ring for keys, focus changes and presses.

`nova_abi::surface` defines the buffer layout and the protocol that both sides share. A surface is four pages of 32-bit words. Words 0–3 hold the presented and acknowledged frame numbers and the head and tail of a key ring. Words 4–19 hold the ring, one key byte per word. Pixels start at word 32 as 0xRRGGBB values, 96 by 40, row by row. Both sides access every word atomically, so a hostile peer can corrupt the content of a frame but cannot cause undefined behavior in the other.

- **Presentation.** The client draws only while the presented and acknowledged numbers are equal. After drawing, it increments the presented number with release ordering. The server reads it with acquire ordering, copies the pixels into its own memory and stores the number as acknowledged with release ordering. A well-behaved client therefore never changes a frame while the server copies it. The server composites only its own copies, so a client that keeps drawing cannot tear the screen during a repaint.
- **Keys.** The server writes each key into the ring and advances the head with release ordering. The client reads keys in order and advances the tail. The server drops a key and reports it when the ring holds 16 unread keys. A client that moves its tail past the head makes the ring look full; it cannot make the server write outside the ring.

The renderer gains `render_with`, which draws a surface in the body of its window instead of the window's text. It scales each surface pixel like the text, clips the surface to the body and merges runs of equal pixels in a row into one rectangle.

## Server

The server attaches the display, creates two surfaces, then spawns `desktop.elf client 1` and `desktop.elf client 2` and grants each its surface read-write. Each client waits for its grant, checks that it is four writable pages, draws its label and presents the first frame.

When no input is pending, the server collects new frames from both surfaces, repaints the windows that changed and reports `Desktop: window N frame F` after painting them. If nothing changed, it yields. Pointer input keeps driving the model from ADR 0084: windows are raised, focused and dragged by the server alone. A key other than Escape goes into the ring of the focused window's client. Escape closes the desktop.

A client that faults is retired like any other child, and retirement releases its grant. The server keeps compositing the last frame it copied and keeps serving the other client. The test client faults on `!` to show this.

## Ownership

The server owns both buffers for its whole life and never destroys them while running, so its views of them stay valid. Each client's view is valid while the client runs, because the server ends grants only by exiting, and the same retirement cancels the clients before they run again. The copied frames live in the server's static memory, and only the server's single thread writes them.

## Test

`cargo xtask test-desktop` keeps the ADR 0085 phase. After the shell exits it types `run desktop` at the boot prompt and requires:

1. Two buffer creations, two client spawns and two read-write grants, then the layout and frame 1 from both clients.
2. Keys `h` and `i` reach only the focused second window as frames 2 and 3. The capture shows both client backgrounds and labels, and `hi` only in the second surface.
3. After a click focuses the first window, `!` faults its client. The kernel releases that client's grant, and the server stays up.
4. A click focuses the second window again and `x` arrives as frame 4. The capture keeps the first window's last frame and shows `hix` in the second.
5. Escape closes the desktop. The guest prints the display release, both buffer destructions, the cancellation of the remaining client and `Desktop closed.`, and no dropped key.
