# ADR 0077 — Track residency before editing or reclaiming task roots

A task root owns its private lower-half page tables and data frames. The kernel can edit those tables or return their frames to the allocator only after all CPUs have stopped using the root. The shared supervisor mapping keeps its separate shootdown protocol. [ADR 0076](0076-shared-tlb.md)

Each task root tracks up to 64 logical CPU slots. A CPU acquires a pin before loading the root, and releases its previous pin after loading a different root. NovaOS runs with PCID and global pages disabled, so reloading CR3 invalidates the previous local translations. The bootstrap root is permanent and needs no pin. [Intel SDM, CR3 and invalidation of TLBs](https://cdrdv2-public.intel.com/835754/253668-sdm-vol-3a.pdf#page=149)

An atomic count makes pins exclusive with page-table edits and retirement. It reserves each pin before publishing its bit and holds the reservation until the bit has cleared. The bitset identifies CPUs for diagnostics. Exclusivity always uses the count, including during either interval when the count and bitset differ. A heap edit holds its guard until the mutation or rollback finishes. Retirement changes an idle root to a terminal state before the kernel removes its owner and scrubs and releases its private frames.

The BSP still owns scheduling and task lifecycle operations. System calls that change private mappings enter the bootstrap root before seeking an edit guard. A busy root returns the existing `TASK_BUSY` status. The current BSP-only task reclamation paths expect all users to have stopped and enforce this invariant when retiring the root. Deferred retirement and cross-CPU edits are future work.

The boot probe lets one ready AP load a disposable task root without entering user mode. It verifies the AP's CR3 and residency bit, expects retirement to fail, and retires the root once the AP confirms departure. Any timeout or inconsistent reply leaves ownership of the disposable root and all its frames intact for the remainder of the boot.
