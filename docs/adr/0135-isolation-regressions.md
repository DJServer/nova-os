# ADR 0135 — Isolation regression policy

An active child retains the unspent portion of each guarantee even when a sibling can claim entitlement through their parent. A child that has remained idle for the full activity window lends its unused share. The parent limit still applies. Measure admission separately from delivery. The current root-only reservation check violates this policy below the root. Keep dispatch changes in Milestone 137.

Only the dedicated Terminal history operation should read or write the system history. A successful save publishes the complete logical record in a single volume write with zero padding. A failed replacement can leave the prior committed record. A clear does not scrub fallback generations, unallocated blocks, snapshots or drive caches.

Normal COM1 writers must acquire ownership before emitting a formatted message. A timeout returns a formatting error without accessing the UART or releasing the current owner. Panic reporting uses the configured UART without reinitialization, makes a bounded attempt and may lose diagnostics under contention. Halting must not depend on a previous writer completing.
