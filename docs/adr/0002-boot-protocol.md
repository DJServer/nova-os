# 0002. Load the kernel ELF with Limine under UEFI

**Status** Accepted and boot-tested.

**Context.** UEFI launches PE/COFF applications. NovaOS needs a freestanding ELF, a mapped stack and a classified physical map after firmware boot services have ended. Maintaining a custom firmware application would add ELF loading, page table setup and firmware exit handling to the first milestone.

**Decision.** Vendor BOOTX64.EFI and the license from Limine v9.2.3-binary, commit 9246bb78f446962aae5b0a291db4be32f9866ba6. Keep its configuration separate from the ELF. Request protocol base revision 3 and the revision-zero memory map using constants from this release's limine.h. The checked-in SHA256SUMS fixes the binary content. [Pinned upstream tree](https://github.com/limine-bootloader/limine/tree/9246bb78f446962aae5b0a291db4be32f9866ba6)

**Consequences.** The normal build needs no loader download, UEFI Rust target or nightly compiler. Limine and firmware are trusted dependencies. Every upgrade must review the protocol header, replace the binary and license together, verify the digest and repeat ordinary, smoke and panic boots. The fallback FAT image is scoped to QEMU UEFI.
