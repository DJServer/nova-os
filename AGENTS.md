# Working on NovaOS

Keep architecture and development documentation in English. Report results to the project owner in Russian. Run Cargo commands from the workspace root so Cargo picks up the kernel target configuration.

Keep hardware access in hal, loader-specific assumptions in boot, and host-testable memory arithmetic in abi. The kernel owns startup policy. Keep unsafe operations small and document the privilege, ownership, lifetime or mapping invariant at each operation. Introduce shared mutable state only with a documented owner and synchronization strategy.

Use the pinned toolchain and lockfile. Run cargo xtask check and cargo xtask test for kernel or boot changes. Exercise cargo xtask image and the ordinary run path when changing packaging. Report serial observations and process exit codes for QEMU regressions. Record architecture changes in docs/adr and keep specifications aligned with the implementation. Attach measurements and the machine configuration to performance claims.
