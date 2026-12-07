# Milestone 097 — Kernel object limits acceptance

Built on `main` at `863ab88`. [ADR 0097](../adr/0097-kernel-object-limits.md) charges task slots, domain table entries, buffers and grants to domains. It applies the guarantees and limits of [ADR 0096](../adr/0096-memory-guarantees-and-limits.md) to them, following [ADR 0093](../adr/0093-tenant-resource-model.md).

## Criteria

| Criterion | Evidence |
| --- | --- |
| Tasks, mailboxes, buffers and grants are bounded per domain. | Each task slot, created domain, buffer and buffer grant is charged to one domain and admitted against its limits. The victim's domain limit refused its third subdomain, and its grant limit of zero refused a grant, both with over limit (39). Mailboxes sit in task slots, so the task limits bound them (ADR 0097). |
| Kernel objects come from the domain's charge. | Kernel objects are entries of fixed tables and allocate no frame. Each domain is charged in table entries, and each table's capacity is the entries it can hold: 3 tasks, 6 domains, 2 buffers and 4 grants in the supervisor's program. |
| A tenant that allocates without end cannot deny another a task or a domain. | The adversary's task created subdomains until busy (3). It stopped after 2, with a free capability slot and two free table entries left. A second adversary task was refused with busy while a child slot was free. The victim then created its 2 guaranteed subdomains, which filled the table, and started a task in its guaranteed slot. |
| Admission control rejects unbackable guarantees. | An adversary guarantee of 2 tasks, when only one slot was left to guarantee, was refused with overcommit (40). |
| Teardown returns every entry. | Destroying each tenant cancelled its task and removed 3 domains, and the adversary's grant was released. The root then held only the supervisor's task again, with no domain, buffer or grant. The kernel asserts at every usage query that each ledger matches the objects themselves. It also asserts that removed domains hold nothing after a destroy. |
| Preserve earlier behavior. | The Milestone 094 to 096 phases of `run domains` and every other console, desktop, storage, network and SMP scenario pass. Memory reports name their resource, and a full tree returns no unit left instead of the root's limit. |

## Reproduce

- `cargo xtask test-domains` boots the domains image and runs `run domains` twice. The serial log is in `target/genesis/serial-console-domains-probe.domains.serial`.
- `cargo test -p nova-tests --test domains` runs the tree, capability, ledger, quota and resource tests.
- `cargo xtask check`, `cargo xtask test` and `cargo xtask image` gate integration.

## Observed results

2026-12-07, macOS arm64 host, Rust 1.100.1 and QEMU 11.1.4. The guests used x86_64 UEFI on Q35 with TCG and 128 MiB RAM.

| Check | Result |
| --- | --- |
| `cargo xtask check` | Exit 0. |
| `cargo xtask test-domains`, alone and within `cargo xtask test` | Exit 0 each time, and QEMU exited 59 after `halt`. |
| `cargo xtask test` | Exit 0. All 184 host tests and 83 QEMU scenarios passed, the domains guest among them. The first run stopped in the `Buffers` scenario: a third buffer met the system domain's default limit, which equals the capacity, and returned over limit instead of busy. Admission now ignores limits at the capacity (ADR 0097), and the second run passed. |
| Mutations | Six mutations were caught. Without the domain or task admission, the kernel stopped at its assertion that charges fit the capacity. Without the grant admission, the victim passed its grant limit. Without returning a released grant, or a destroyed domain's entry, the kernel stopped at its assertion that removed domains hold nothing. With the root and the system domain counted in the domain capacity, the adversary created a third subdomain and stopped for the wrong reason. |
| `cargo xtask image` | Exit 0. Built `target/genesis/novaos.img`. |

## Scope

The tables are those of one boot-console program and are tiny. Tenant tasks cannot spawn, so the supervisor fills task slots on their behalf. Mailboxes have no counter of their own, and the quotas live as long as one boot-console program.
