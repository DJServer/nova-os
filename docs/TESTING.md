# Testing Genesis

Run cargo xtask check to enforce rustfmt and Clippy with warnings denied on host targets and all three freestanding configurations. Run cargo xtask test to exercise memory accounting on the host, then boot three times with fresh firmware variables. Host tests exercise overflow, alignment, overlapping usable ranges, reserved/unknown classifications and propagation of errors from descriptor traversal.

| Guest | Expected evidence | QEMU exit |
| --- | --- | --- |
| Smoke, 128 MiB | Matching version/architecture, positive descriptor count, usable bytes within installed RAM | 33 |
| Same smoke image, 256 MiB | Same checks and more usable memory than the smaller guest | 33 |
| Panic probe, 128 MiB | Valid report followed by a panic diagnostic with the probe's specific reason | 35 |

The guest writes 0x10 or 0x11 to the isa-debug-exit device; QEMU reports twice the value plus one. Each run has a 60-second deadline. The supervisor kills and reaps overdue guests and rejects unexpected exits or serial results. Inspect target/genesis/*.serial after failures. Test images and build directories are separate from the ordinary image. The ordinary kernel uses CLI/HLT after reporting and has no debug-exit device.

GitHub Actions runs the same commands on an Ubuntu 24.04 x86_64 runner. For a local reproduction comparison, build cargo xtask image in two fresh checkouts with the same tool versions and compare SHA-256 of both the ELF and raw image. The memory numbers can vary with firmware and kernel size, so tests check relationships and bounds.
