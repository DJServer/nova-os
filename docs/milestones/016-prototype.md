# NovaOS 0.1.0 first prototype

The first phase covers milestones 001–016. NovaOS boots an independent x86_64 kernel through UEFI and Limine, validates the physical memory map and runs a separately linked user ELF. The single-CPU scheduler runs two clients and two services in four address spaces. Each client can block on its own mailbox. Task retirement revokes its endpoint rights and scrubs its private frames.

## Release contents

The ZIP contains the 16 MiB FAT disk `novaos.img`, the kernel and user ELFs, their licenses and `SHA256SUMS`. The companion `.zip.sha256` file covers the whole ZIP. Check the companion file beside the ZIP and then check the inner manifest after extraction with `sha256sum -c`. On macOS, `shasum -a 256 -c` is equivalent for these manifests.

## Boot the packaged disk

Use QEMU and a matching non-Secure-Boot EDK II firmware pair. Set `OVMF_CODE` and `OVMF_VARS` to the paths for the code and variable templates. From the extracted directory, copy the variable template and start the disk.

```sh
cp "$OVMF_VARS" nova-vars.fd
qemu-system-x86_64 -machine q35,accel=tcg -m 128 -smp 1 -display none \
  -serial mon:stdio -nic none -no-reboot \
  -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF_CODE" \
  -drive "if=pflash,format=raw,unit=1,file=nova-vars.fd" \
  -drive "if=ide,format=raw,snapshot=on,file=novaos.img"
```

COM1 reports a reply of 42 for request 41 and a reply of 118 for request 59. All four tasks exit from user mode. Use Ctrl-A then X to quit QEMU.

## Acceptance from source

Run `cargo xtask check`, `cargo xtask test` and `cargo xtask release`. The first-phase suite included 22 headless boots and checked that the first service could fault and restart while the second pair completed its original request. The release command checks both packaged ELF files and runs the ordinary disk. It requires both replies, all four retirements and a monitor reading of CPL 0, HLT 1 and IF clear under the bootstrap root.

Use the pinned Rust toolchain, GNU mtools, QEMU, an EDK II firmware pair and Python 3. The release command writes the ZIP, its checksum and the acceptance logs under `target/genesis/`. The ZIP stores sorted members with fixed metadata. CI compares it against a fresh source archive on the same runner. Build inputs and host tool versions define the reproducibility comparison.

## Prototype boundary

Acceptance covers QEMU q35/TCG with one virtual CPU and the project-supplied static user ELF. Physical machines, Secure Boot, device drivers beyond the boot and demonstration path, persistent storage, SMP and dynamically created tasks remain outside this release.
