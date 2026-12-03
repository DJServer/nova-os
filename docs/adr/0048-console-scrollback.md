# 0048. Retain earlier framebuffer console lines

**Status.** Accepted.

**Decision.** Keep the visible text and up to 64 earlier physical lines in a bounded ring. Wrapped lines occupy their own rows. When the ring fills, reuse its oldest line. Keep the live cursor independent of the displayed history.

Decode Page Up, Page Down and End as keyboard events handled by the kernel console. Each page is the height of the visible viewport. Typing and live output restore the live viewport. The history view displays an End shortcut.

**Consequences.** The boot console and user shell share the same history. Application input gates and COM1 continue to use the byte stream. The keyboard navigation events stay within the framebuffer console.

[QEMU keyboard codes](https://github.com/qemu/keycodemapdb/blob/master/data/keymaps.csv)
