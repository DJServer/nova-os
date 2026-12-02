# 0026. Persist a shell note on a separate ATA disk

**Status.** Accepted.

**Decision.** Attach a writable raw QEMU data image independently of the boot disk. Use a polled ATA controller in the HAL and give the parent shell a register-only interface for staging and retrieving one short note. Verify the disk signature before writing. Alternate checksum-protected records when saving and flush the ATA cache before acknowledging a write.

**Consequences.** A fresh guest can read a note from the same backing file. A damaged newer record leaves a valid older one available. The shell's child applications receive no storage authority. Persistent named files are a later milestone.
