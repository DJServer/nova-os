# Desktop acceptance — Installed Apps

Install a native package with `pkg install FILE.npkg`. Return to the boot console, start the desktop with `run desktop` and choose **Apps → Installed Apps**. [Installed Apps decision](../adr/gui-installed-apps.md)

| Criterion | Verification |
| --- | --- |
| Discover registered package names. | QEMU installs two packages through the shell and leaves a third staged. The launcher capture shows the two registered names. A host test checks validation, ordering and pagination at the 16-entry registry limit. |
| Start a graphical application from the installed source. | QEMU selects `pocket-notes` from the submenu, observes a disk child and a presented surface, then types `pack` into its window and checks the resulting pixels. |
| Reuse the window slot and handle console-only packages. | QEMU closes the graphical package, selects `quiet-tool`, verifies that its child is collected without blocking, checks the No graphical window message and closes it normally. |
| Keep package authority scoped. | The test desktop is denied raw launch and package mutations. A demo child is denied package enumeration and package launch. |

## Reproduce

- `cargo test --locked -p nova-tests --test desktop_apps --test pointer --test surface`
- `cargo xtask test-desktop-apps`, also included in `cargo xtask test-desktop` and `cargo xtask test`. The guest trace and captures use the `desktop-apps` and `desktop-installed` names under `target/genesis`.

## Observed results

2026-12-10, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The package guest used x86_64 UEFI, Q35, TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| Focused host tests | Exit 0. All 35 desktop-app, pointer and surface tests passed. |
| `cargo xtask test-desktop-apps` | Exit 0. QEMU exited 59 after `halt`. The shell installed two packages. The launcher showed just the registered names. It started two disk children, displayed and edited the graphical client, collected the console-only child and passed the denied-operation probes. |

Early QEMU runs faulted at the guard below the desktop's one-page user stack. Loading the registry after initialization and separating the window, taskbar and menu paint frames corrected the failure.
