# ADR 0092 — Pointer drags in client surfaces

Since [ADR 0087](0087-client-events.md), a client learns only where its surface was pressed. It never sees the pointer move or the button come up, so an application cannot draw a stroke, drag a selection or tell a click from a held press. The roadmap lists pointer motion and release events among the desktop's foundation work ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone holds the pointer for the client whose surface was pressed and delivers its moves and its release.

## Protocol version 2

The surface protocol becomes version 2: the protocol word is 0x4e530002. The header, the ring and the existing event words are unchanged. Two event kinds are added, with the coordinate layout of a press, X in bits 23–12 and Y in bits 11–0:

- **Move (4).** The pointer moved to another surface pixel while a press on this surface holds it.
- **Release (5).** The primary button came up, ending the press.

A client of version 1 refuses a version 2 surface through the existing check, so it never receives the new kinds.

## Grab

- **Start.** A press on the part of a window body that shows the surface starts a grab for that window's client, after the press itself. A press elsewhere in the body, on a title bar or on the desk starts none.
- **Moves.** While the grab lasts, the server maps the cursor after each pointer packet to a surface pixel and sends a move when the pixel differs from the last one sent. A point off the surface, including one over the other window or the desk, is clamped to the nearest pixel the body shows. Motion without a press is not sent.
- **Release.** The release ends the grab and is sent with the clamped pixel under the cursor. The server reports `Desktop: window N surface release at X,Y after M moves`, where M counts the moves queued during the grab.
- **Focus.** The press that starts a grab focuses its window, and focus changes only on a press, so the holder keeps the focus until the release.

The model is `nova_abi::desktop::SurfaceGrab` with `surface_clamp`, both host-tested.

## Coalescing

The ring holds 16 events and a drag can produce a packet every few milliseconds. The server keeps at most one move per client outside the ring. A new move replaces it, and it is queued when the ring has room, at the latest when input is idle. Before any other event is queued, the pending move goes first if it fits and is dropped otherwise, because the event behind it, a release or a later press, carries a newer position. A dropped move is not reported; a dropped key, focus change, press or release still is.

## Clients

The test client draws a stroke: the pressed pixel, a straight line to each move and a line to the release, with 3 by 3 squares on the press and the release. The stroke model is `nova_abi::trail::Trail`, host-tested. The notes application ignores moves and releases.

## Test

`cargo xtask test-desktop` keeps the phases of Milestones 085 to 091 and adds a drag to the client phase. After the first window takes the focus, the harness presses its surface pixel 10,30, moves to 40,30, 40,10 and then to 120,10, off the surface's right edge, and releases there.

1. The guest must report the press at 10,30 and the release at 95,10, clamped to the edge, after 1 to 60 moves.
2. A capture must show the stroke along both legs and past 40,10 to the edge, the press and release squares, and the background beside the stroke.
3. The later press on the second window must still report its release, at 60,30 after no moves, and no event may be dropped.
