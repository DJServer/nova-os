# ADR 0091 — Window applications from the RAM filesystem

Since [ADR 0086](0086-client-surfaces.md), both desktop clients are the server's own image started with `client N`. They are test clients: each wait for its grant, its protocol check, event decoding and frame handshake is written inline in `desktop.rs`. The roadmap asks for a client library and for real applications that open windows ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone moves the client side of the protocol into a library and runs the first application built on it, a notes editor packaged as its own executable.

## Window library

`nova_user::window` holds the client side of protocol version 1 of [ADR 0087](0087-client-events.md):

- `open` waits for the first grant, requires a four-page read-write buffer and a compatible protocol word and size, and returns the surface.
- An application implements `Application`: `event` applies one decoded event and says whether the picture changed, and `paint` draws the whole picture on the surface canvas.
- `run` opens the surface, applies the events queued before the grant, paints and presents the first frame, and then waits for the server's acknowledgement before taking more events. After each batch of events that changes the picture it repaints and presents again. Unknown event words are skipped. It returns exit code 3 for a wrong buffer and 4 for another protocol, as the inline clients did.
- `surface_at` views a mapped surface buffer. The server uses it for the buffers it creates.

The test clients of window 1 and the fallback for window 2 now use `run` too. Their pictures and the fault on `!` are unchanged.

## Notes application

`notes.elf` is a separate executable in the console image's RAM filesystem, catalog entry 3 after `shell.elf`, `hello.elf` and `desktop.elf`. It shows the label `NOTES` and two lines of up to 15 characters in the colors of the second test client, with the focus bar and press mark of ADR 0087. Printable keys append to the current line. Enter moves to the second line. Backspace deletes the last character, or moves back to the end of the first line from an empty second line. The host-tested model is `nova_abi::notes::Notes`.

## Starting applications

The server finds `notes.elf` by name with task-control operation 5, the catalog name lookup the shell uses, and spawns it by catalog index with spawn with arguments (operation 10) and no arguments. When the image has no `notes.elf`, window 2 runs the second test client as before. The kernel changes two rules for the desktop server:

- Spawn with arguments accepts selection 0 for the server's own image, as before, and any other valid catalog index. Index 0 of the catalog is `shell.elf`, which selection 0 never reaches, so the server can start any window application in the RAM filesystem but not the shell.
- Operation 5 is available to the desktop server as well as the shell.

A started application gets exactly what a test client gets: no display, no input, and only the surface the server grants it.

## Test

`cargo xtask test-desktop` keeps the phases of Milestones 085 to 090, with these changes in the client phase:

1. The serial log must show two spawns in the run: the test client from executable 0 and `notes.elf` from executable 3.
2. Both captures must show the `NOTES` label in window 2: the first column of N lit and its second column clear in its first row.
3. After the fault of client 1 and the press on window 2, the harness types `x`, Enter, `o` and `k`. The isolated capture must show `x` after `hi` on the first line and `ok` on the second line, 10 rows lower: k's first column lit in its first row and o's first column clear in its first row and lit in its fourth.
