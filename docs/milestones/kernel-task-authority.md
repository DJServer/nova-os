# Kernel acceptance — Task authority

[Task authority decision](../adr/kernel-task-authority.md)

| Criterion | Verification |
| --- | --- |
| The delegation rule holds. | `tests/tests/authority.rs` checks every grant from a shell, a desktop server and a domain supervisor. A desktop cannot grant file, network or display access, a shell cannot grant the desktop clients' views, no child holds `CHILDREN`, `SHELL`, `DESKTOP` or `CATALOG`, and a child grants nothing beyond an ordinary spawn. |
| Behaviour is unchanged. | The full `cargo xtask test` passes, with the shell, desktop, network, package, buffer, domain, mailbox, disk quota and disk I/O scenarios that use these rights and the denials that probe them. |

## Reproduce

- `cargo test --locked -p nova-tests --test authority`
- `cargo xtask test`

## Observed results

Observed on 2026-12-11 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy, and 312 host tests passed, among them the 3 authority tests.
- The first full `cargo xtask test` stopped after 564 s in the four-CPU domains scenario. It requires the BSP's AP wakes to exceed half its PIT ticks while idle, and saw 43 wakes against 92 ticks. Two separate `cargo xtask test-domains` runs passed with 39 against 74 and 48 against 85, so this timing threshold has little margin under emulation. Its cause was not investigated further.
- The second full `cargo xtask test` exited 0 in 703 s with 598 verification lines, with 42 wakes against 76 ticks.
