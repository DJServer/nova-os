# Boot contract

The disk is a raw FAT volume with the x86_64 UEFI removable-media path /EFI/BOOT/BOOTX64.EFI. The root contains limine.conf and kernel.elf. The tested target is the QEMU UEFI disk boot path. Physical machine support and Secure Boot enrollment are outside Genesis.

The ELF requests Limine base revision 3 and revision 0 of the memory map request. Assembly defines the protocol markers and writable fields at eight-byte alignment. The linker retains the section even with dead code elimination. A cleared base revision word signals acceptance. An absent response, unsupported response revision or count outside 1 through 4096 aborts startup.

The loader supplies virtual addresses for the response, the pointer array and individual descriptors. The adapter checks nullness, alignment and address arithmetic before access. A trusted loader must supply initialized mapped objects of the claimed extent. Genesis never reclaims those pages. All callers receive only an owned numeric summary.

The normal runner uses q35, TCG, one vCPU and 128 MiB RAM with separate flash code and a fresh copy of the variable store. The disk has no BIOS bootstrap.
