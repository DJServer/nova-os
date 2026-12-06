# ADR 0087 — Versioned client protocol with focus and pointer events

[ADR 0086](0086-client-surfaces.md) gave each desktop client a surface and a ring of key bytes. The roadmap asks for a versioned protocol and for keyboard and pointer events that reach only the focused client ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone versions the surface header and replaces the key ring with an event ring that carries keys, focus changes and presses. The kernel is unchanged.

## Header

The server writes two words into each surface before it grants the buffer. The client checks them before it uses anything else in the buffer:

- **Protocol word**, word 4: `0x4e53` ("NS") in the high half and the protocol version in the low half. This milestone defines version 1. The server stores it with release ordering after the size, and the client loads it with acquire ordering.
- **Size word**, word 5: the surface width in bits 15–0 and its height in bits 31–16, 96 by 40.

A client that finds another protocol word or size exits with status 4 without drawing. A later version may change any word after the protocol word, so the protocol word and its position stay fixed.

The frame numbers keep words 0 and 1. The event ring head and tail take words 2 and 3, and the ring now starts at word 8 with 16 words. Pixels still start at word 32.

## Events

Each ring word holds one event. The kind is in bits 31–28:

| Kind | Event | Payload |
| --- | --- | --- |
| 1 | Key | The byte in bits 7–0: printable ASCII, Carriage Return or Backspace. |
| 2 | Focus | Bit 0: 1 when the client's window gained the focus, 0 when it lost it. |
| 3 | Press | The surface pixel of a primary-button press: X in bits 23–12 and Y in bits 11–0. |

Other kinds and stray payload bits do not decode. The client consumes such a word and ignores it, so a newer server cannot stall an older client. Escape still closes the desktop and never reaches a client.

## Routing

The server owns focus. The window model from ADR 0084 decides it, and pointer input never goes to a client directly.

- **Initial focus.** Before the grant, the server queues a focus event in each surface: gained for the focused window and lost for the other. The client applies the queued events before its first frame, so that frame already shows its focus.
- **Focus changes.** When a press changes the focus, the server queues lost for the previous window's client, then gained for the new one.
- **Presses.** A press on a window body that falls on the surface reaches that window's client, which the press has also focused. `nova_abi::desktop::surface_point` maps the screen point to the surface pixel with the same origin and scale that `render_with` uses. Presses on the title bar, the border, the desktop or the part of the body outside the surface reach no client. The server reports each routed press as `Desktop: window N surface press at X,Y` after the press itself.
- **Keys.** Keys go to the focused window's client, as in ADR 0086.

When a ring is full, the server drops the event and reports `Desktop: window N dropped an event` once until an event fits again. A client that has faulted stops consuming, so its ring fills without flooding the console.

## Client

The test client keeps its text, its focus state and the pixel of its last press. While its window has focus it draws a two-row bar along the bottom edge of its surface in its text color. It marks the last press with a three-by-three square centered on the pixel and clipped to the surface.

## Test

`cargo xtask test-desktop` keeps both earlier phases and extends the client phase:

1. The capture after `hi` shows the focus bar on the second client only, and no mark.
2. The press that focuses the first window falls outside its surface. The first client draws frame 2 with the focus bar before `!` makes it fault.
3. A press on the second client's surface pixel 60,30 focuses its window. The guest reports the routed press, and the press is the only one routed during the run.
4. After `x`, the harness waits until no frame has been reported for half a second. The capture shows `hix`, the focus bar and the mark on the second client, and the first client's last frame with its focus bar.
5. The guest reports no dropped event.
