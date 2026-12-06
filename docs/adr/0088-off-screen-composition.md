# ADR 0088 — Off-screen composition in the desktop server

The desktop server from [ADR 0085](0085-user-space-desktop.md) to [ADR 0087](0087-client-events.md) repaints damage straight into the framebuffer. The renderer paints the desktop color, then each window from back to front, then the cursor, so a pixel under a window or under the cursor is written several times per repaint. The framebuffer mapping is uncached, so every write reaches device memory, and the screen can show the intermediate colors. The roadmap asks the display server to use double buffering ([roadmap](../ROADMAP-DESKTOP-PREVIEW.md#nova-desktop)). This milestone composes each repaint off-screen and copies only finished pixels to the framebuffer. The ABI and the kernel are unchanged.

## Bands

A back buffer for the whole screen would need 4 MiB at 1280 by 800, far beyond the 64 KiB task heap. The server therefore composes the damage in bands. `nova_abi::paint::Band` is a canvas over a slice of 0xRRGGBB pixels that stands for one rectangle of the screen and ignores drawing outside it. `nova_abi::paint::compose` walks a damage rectangle band by band:

1. It takes bands as wide as the damage and as tall as the buffer allows. A damage rectangle wider than the buffer is split into columns as well.
2. It passes each band to a draw function, which must paint every pixel of the band because the buffer still holds the previous band.
3. It passes the finished band to a show function.

The server's draw function is `render_with` limited to the band, and its show function copies the band into the framebuffer row by row with volatile writes in the framebuffer's channel order. Every pixel of the damage is therefore written to the framebuffer exactly once per repaint, already in its final color. Within a band, the screen never shows a window's background before its content or the desktop color under the cursor.

The band is 7 rows of 2048 pixels, 56 KiB. The server allocates it from its task heap when it starts and reports `Desktop memory unavailable.` and exits with status 1 if the heap cannot supply it. Clients run from the same image but never allocate it, so their tasks keep the size they had before.

## Ownership

The server task owns the band for its whole life and only its single thread draws. The framebuffer mapping and its write rules are those of ADR 0085. The kernel console still draws directly.

## Accounting

The display counts every framebuffer pixel it writes. Each repaint counts the pixels of its damage rectangle, clipped to the screen. Before the closing report, the server prints `Desktop painted: R repaints, D damaged pixels, W framebuffer writes.` Off-screen composition keeps W equal to D.

## Test

`cargo xtask test-desktop` requires W to equal D, with at least one repaint, in both the `run-desktop` phase and the `run desktop` phase. Every earlier capture check still applies, so the composed pixels must match what the direct renderer produced. Host tests check band clipping, including rectangles that overflow, and require composition through several band shapes to produce the same pixels as direct rendering while writing each damaged pixel once and nothing outside the damage.
