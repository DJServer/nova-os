# 0143 — Task publication and single-shell idle accounting

## M142

Use the existing charged object pages and domain reservations for scale
checks. Exercise a temporary task before each group so live IDs have gaps.
Keep actual IDs for reaping on a 32 KiB probe stack. At peak, send a unique
challenge to every tenant before collecting any replies. A reply proves
progress by a member of the group, not equal service for all 16 workers.

The four-vCPU run initially panicked at task reporting. A short child
retired on an AP between publication and the BSP reading its address space.
Capture the four scalar launch fields before publishing the child and
print the copy after leaving the runtime lock. No mapping or reference is
retained. Physical records already grow and shrink on demand. Virtual
slot ranges and queue links are still bounded. A future change must grow
the queue index, occupancy maps, domain accounting and page directories
together and charge the metadata before expanding capacity.

## M143

The shell input gate is admitted only for the sole live shell. Retain
the execution claim, poll both input devices with interrupts masked,
release device access and use the existing interruptible halt. The
ring-zero PIT handler returns to the same gate. The next 100 Hz tick
bounds rechecking even if input arrived between polling and halt. No
runtime lock is held across sleep. Exclude the interval around the halt
and interrupt return from the active claim and charge remaining work
before rolling the ledger. This interval includes interrupt overhead.
The boot prompt outside a running program still polls. This does not
implement a general multi-client console or a dedicated serial IRQ.

A 30-second no-input regression checks a resumed shell command, a
minimum of 20 guest seconds and 100 rolls and a charge below or equal
to five percent. This is a regression threshold, not a host power or
desktop idle measurement.
