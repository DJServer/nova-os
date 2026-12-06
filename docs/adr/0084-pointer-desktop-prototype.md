# ADR 0084 — Pointer input and desktop prototype

[ADR 0085](0085-user-space-desktop.md) moved the desktop into a user program and removed the kernel `desktop` command. The input, model and rendering decisions below still apply.

The desktop track starts with a software-rendered prototype on today's framebuffer and keyboard ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). It needs pointer input, a cursor, bitmap text, two movable windows and an event loop. The display server will move to user space later. This prototype fixes the input decoding and the window behavior that the server will inherit, and adds a repeatable pointer test.

## Pointer input

- **Controller.** The PC's i8042 controller serves the keyboard on its first port and a mouse on its auxiliary port. Initialization disables both ports, masks both IRQs, keeps scan-code translation and turns on the auxiliary clock. It then configures the keyboard as before. Next it enables the auxiliary port and sends the mouse set-defaults and enable-reporting commands through the controller's write-to-auxiliary command. Each command must return an acknowledgement from the auxiliary port. Without the acknowledgements, the port is disabled again and the keyboard works alone.
- **Ownership.** `nova_hal::keyboard::Ps2Keyboard` remains the only owner of the controller. The BSP polls it with interrupts masked, as before. `poll` reads keys and discards auxiliary bytes. Otherwise mouse movement at the console would fill the controller's single output byte and stop keyboard input. `poll_input` decodes both ports.
- **Packets.** `nova_abi::pointer::PacketDecoder` decodes the standard three-byte packet. A first byte without the always-set bit 3 is discarded, so the decoder finds the next packet boundary after a lost byte. A packet with either overflow bit set is consumed and dropped. Movement is the 9-bit two's-complement value of the low byte and its sign bit. The decoder reports Y downward, in screen order. A parity or timeout error resets only the decoder of the port that sent the byte. The desktop also resets the pointer decoder when it opens, because the console may have discarded part of a packet.
- **Scope.** The prototype accepts the three-byte packet only. Wheel and five-button extensions, IRQ-driven input, USB HID and absolute tablets are out of scope.

## Desktop model

`nova_abi::desktop::Desktop` holds all prototype state as integer geometry, so host tests cover it:

- The cursor moves by the packet's counts, without acceleration, and stays on screen.
- Two windows, each 3/8 of the screen, start overlapping. The window order runs from back to front, and the front window has focus.
- A left press raises and focuses the window under the cursor. A press on a title bar also starts a drag that keeps the cursor's offset from the window corner. Moving with the button held moves that window. Its title bar stays fully on screen, so the window can always be grabbed again. The release ends the drag. A press on the desktop changes nothing.
- Typed printable bytes go to the focused window, which keeps 24. Backspace removes one.
- Every update returns the damage rectangle that must be repainted. That rectangle covers the old and new cursor, the old and new frame of a moved window, and both windows when focus changes.

## Rendering and event loop

The `desktop` console command borrows the console's framebuffer, draws the whole desktop and polls the controller and the serial port.

- **Repaint.** The kernel paints the damage through a clipped canvas: the desktop color first, then each window that intersects the damage from back to front, then the cursor.
- **Coalescing.** Movement is coalesced: the loop accumulates damage and paints when input goes idle. A button event or a typed byte paints at once, before its serial report.
- **Reports.** The serial line describes the screen the report follows. The test therefore captures the screen after each line. Reports go to the serial port only; the screen belongs to the desktop.
- **Exit.** Escape, from the keyboard or the serial port, closes the desktop. The console then repaints its history and reports the number of pointer packets and discarded bytes.

The prototype writes directly to the front buffer. Double buffering, a user-space server, surfaces in shared buffers ([ADR 0083](0083-revocable-shared-buffers.md)), and input routing by capability are left for the server milestones.

## Test

`cargo xtask test-desktop` drives the console guest through the QEMU monitor:

1. It moves and clicks the mouse at the console prompt, then types `desktop` with the keyboard.
2. It reads the reported layout and moves to the second window's title bar with `mouse_move`.
3. It drags that window across the first window's body.
4. It types into the focused window.
5. It presses the uncovered part of the first window.
6. It closes the desktop with Escape.

The serial reports must match the expected press positions, the moved corner, the text and nothing else. Screen captures must show the following:

- the dragged title bar over the first window;
- the vacated area repainted;
- the focus colors swapped after the press;
- the first window's body covering the overlap after the raise;
- the restored console.
