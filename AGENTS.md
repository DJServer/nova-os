# Working on NovaOS

Keep architecture and development documentation in English. Report results to the project owner in Russian. Run Cargo commands from the workspace root so Cargo picks up the kernel target configuration.

Keep hardware access in hal, loader-specific assumptions in boot, and host-testable memory arithmetic in abi. The kernel owns startup policy. Keep unsafe operations small and document the privilege, ownership, lifetime or mapping invariant at each operation. Introduce shared mutable state only with a documented owner and synchronization strategy.

Use the pinned toolchain and lockfile. Run cargo xtask check and cargo xtask test for kernel or boot changes. Exercise cargo xtask image and the ordinary run path when changing packaging. Report serial observations and process exit codes for QEMU regressions. Record architecture changes in docs/adr and keep specifications aligned with the implementation. Attach measurements and the machine configuration to performance claims.

Before designing or modifying a subsystem, read [the product vision](docs/VISION.md), [the design principles](docs/DESIGN_PRINCIPLES.md) and the active release roadmap. Preserve tenant isolation as the primary release priority. Apply least authority, resource accounting, fault containment, privacy, explicit human control and evidence-driven acceptance. AI and compatibility features are optional research tracks, not authority to expand scope. Document any deviation in an ADR and distinguish measured results from targets. Do not claim a feature is verified unless the relevant tests or review were performed.

## Architecture review and regression prevention

M177 is paused at ab02b67. Follow the [review gate](docs/ROADMAP-RESOURCES.md#architecture-review-before-m177)
before resuming dispatch implementation. Keep local QEMU runs at eight
vCPUs or fewer. Set `NOVA_LOCAL_SMP=1` for local xtask commands and
check explicit CPU arguments. Preserve higher-count release requirements.

Before changing shared state, read the [ownership map](docs/architecture/OWNERSHIP.md),
[lock graph](docs/architecture/LOCKING.md), [invariants](docs/architecture/INVARIANTS.md)
and affected [debt items](docs/audit/TECHNICAL-DEBT.md). Update the relevant
contracts in the same change. Document the following in the change or ADR.

- Name the owner, publication and commit point, authority, payer, lifetime,
  cancellation, rollback, quiescence and reuse rule. Identify who can make
  progress if a peer stops. Include IRQ context and remote waits.
- Record new acquisition edges and bounds on work under guards. Avoid
  global coordination on ordinary dispatch. Reject a replacement that
  serializes independent work through a shared queue, lock or worker.
- Give temporary dependencies an owner, removal milestone and failing
  scenario. Preserve counterexamples and failed runs. Close items only
  with revision-specific evidence.
- Exercise an adversarial operation alongside an unrelated victim. Check
  accounting and progress on failure as well as success. Cover relevant
  ordering races with deterministic host tests and real guest probes.
- For critical paths compare equal work, including fallback, retries,
  observer effects, p95/p99, throughput and sample counts where applicable.
  Distinguish local tests from hardware claims. Explain missing evidence.

Start with focused tests during development. Keep the required check and
test commands above for kernel or boot changes. Documentation-only reviews
should validate links, numbering and consistency with source and logs.
