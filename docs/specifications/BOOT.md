# Boot contract

The disk is a raw FAT volume with the x86_64 UEFI removable-media path /EFI/BOOT/BOOTX64.EFI. The root contains limine.conf, kernel.elf and the user.elf module. The tested target is the QEMU UEFI disk boot path. Physical machine support and Secure Boot enrollment are outside Genesis.

The kernel ELF requests Limine base revision 3 and revision 0 of the memory map, executable address, higher-half direct map (HHDM) and module features. Assembly defines the protocol markers and writable fields at eight-byte alignment. The linker retains the request section. A cleared base revision word signals acceptance. An absent response or map count outside 1 through 4096 aborts startup. Compatible feature responses supply the revision-zero fields used by the adapter. See the [Limine v9.2.3 header](https://raw.githubusercontent.com/limine-bootloader/limine/v9.2.3/limine.h).

The loader supplies virtual pointers for responses, the descriptor pointer array and individual descriptors. The adapter checks nullness, alignment and address arithmetic before access. A trusted loader supplies initialized mapped objects of the claimed extent. The adapter copies the descriptors into a kernel-owned buffer and derives the physical kernel range from the executable address response and page-aligned linker bounds. It copies the HHDM offset for page-table construction before switching CR3. Loader-owned pages remain reserved for this milestone.

The ordinary image requests one module, `user.elf`. The console configuration requests `user.elf` followed by `hello.elf`. The boot adapter verifies the expected file count and bounds each nonempty module to 16 KiB before copying into kernel-owned storage. The kernel validates the ELF bytes after the root switch. A rejected hello image marks that program unavailable while the console and demo can still start. See the [Limine configuration reference](https://raw.githubusercontent.com/limine-bootloader/limine/v9.2.3/CONFIG.md).

The normal runner uses q35, TCG, one vCPU and 128 MiB RAM with separate flash code and a fresh copy of the variable store. The disk has no BIOS bootstrap.
