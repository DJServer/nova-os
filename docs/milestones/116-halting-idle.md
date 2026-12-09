# Milestone 116 — Halting idle acceptance

Built on `main` at `f265e92` and rebased onto `c20f978`, which adds Codex's resizable Notes and graphical Terminal to the desktop. [ADR 0116](../adr/0116-halting-idle.md) makes the idle BSP of ADR 0115 halt instead of spinning. PIT ticks reach it in ring zero, and an AP that returns a task or serves a call while the BSP idles wakes it with a fixed IPI. When lending starts, the BSP enables its local APIC to receive the wake. LINT0 stays in ExtINT, so the legacy PIC still reaches the BSP. This is the ninth step of roadmap item 7.

## Criteria

| Criterion | Evidence |
| --- | --- |
| The idle BSP halts. | Four-vCPU domain guest: `idled 9 times beside lent tasks, woken 10 times by APs and 2 times by the PIT`. Each wake ended a halt or arrived after one. |
| APs wake the BSP sooner than the PIT. | The domain harness requires more AP wakes than idle PIT ticks. A run without the BSP's EOI fails it. |
| The PIT still drives the BSP. | Every guest completes with the BSP's APIC enabled, including the 256- and 16-vCPU guests and the desktop. |
| Idle ticks are counted apart from task time. | The loan report carries the idle tick count. |

## Reproduce

- `cargo xtask test-domains` and `cargo xtask test-tenants` run the four-vCPU guests. Serial logs are in `target/genesis/`.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-09, macOS 27.2.1 arm64 host with 11 cores and 18 GiB, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test` | Exit 0. All 240 host tests and every QEMU scenario passed. Four-vCPU domain guest: `AP loans: 39 slices of ordinary tasks ran on 2 APs; the APs served 41 system calls, 20 slices ended at a served yield and 9 at a served mailbox wait; 4 system calls and 0 faults restart on the BSP, 2 of the calls given back for a recall; 6 slices were preempted; the BSP recalled 8 running and cancelled 0 offered, and idled 9 times beside lent tasks, woken 10 times by APs and 2 times by the PIT.` Four-vCPU tenant guest: 138 slices, 203 calls served, 68 at a served mailbox wait, and no idles. Its observer checked 3110 snapshots, and 5933 of the lock's 20051 acquisitions waited. The 256-vCPU guest reached the prompt in 24.6 s and the 16-vCPU guest in 3.2 s. |
| Mutations | Three of five mutations were caught:<br>- **No wake.** With APs never sending the wake, the domain harness found `woken 0 times`.<br>- **LINT0 masked.** With the PIC cut off from the enabled APIC, the four-vCPU domain guest missed its second prompt.<br>- **No EOI.** With the wake gate not acknowledging its APIC, only the first wake arrived, and the PIT woke the BSP 7 times against 1 AP wake. The harness rule that AP wakes outnumber idle ticks caught it; the first harness, which only required a wake, did not.<br>**Survived: mark after the last look.** With the idle mark set after the queue check, every test passed. The race it opens costs at most one PIT period, and one run showed a PIT wake.<br>**Survived: no acknowledgement of an idle tick.** With the ring-zero tick unacknowledged, every test passed. At most a tick or two arrives while the BSP idles, and the scenarios end without depending on later BSP ticks. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |
| After the rebase | `cargo xtask check` and `cargo xtask test` passed on the combined tree: 245 host tests, every QEMU scenario. The domain guest idled 8 times, woken 9 times by APs and once by the PIT. The 256-vCPU guest reached the prompt in 22.2 s. |

## Findings

- **The APIC and the PIC.** Enabling the BSP's APIC with LINT0 masked stops the PIT on QEMU. The mutation confirms that LINT0 must be in ExtINT.
- **A weak first check.** Requiring one AP wake let a missing EOI pass, because the first wake still arrived. Comparing AP wakes with idle ticks catches it.
- **A mutation tool slip.** One mutation run was cut short by a closed pipe before it restored its file. The next ordinary run failed, the diff showed only the mutated line, and the file was restored from its backup before the reruns recorded here.
- **CPU-scale timing.** The 256-vCPU guest took 24.6 s in this run, within the 21.3–33.0 s spread recorded in Milestones 114 and 115.

## Scope

The idle BSP still runs inside the gate of the call that stopped its task. A separate idle context, per-CPU queues that let APs take queued tasks themselves, and the calls that still execute on the BSP remain for item 7.
