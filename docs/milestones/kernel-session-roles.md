# Kernel acceptance — Session leaders and parent roles

[Session roles decision](../adr/kernel-session-roles.md)

| Criterion | Verification |
| --- | --- |
| No child holds `LEADER` or a role's own right, whatever its parent grants. | Host test `no_child_holds_a_role_call_and_only_the_terminal_spawns`. |
| Shell, desktop, Terminal, domain supervisor, manager and probe programs keep their spawn and task-control behaviour. | The full `cargo xtask test`. |

## Reproduce

- `cargo test -p nova-tests --test authority`
- `cargo xtask test`

## Observed results

Observed on 2026-12-12 on an Apple Silicon Mac running QEMU's x86_64 TCG emulation:

- `cargo xtask check` passed with Clippy.
- The full `cargo xtask test` exited 0 in 943 s with 614 verification lines, as before the change.
