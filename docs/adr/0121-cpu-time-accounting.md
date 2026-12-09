# ADR 0121 — CPU time accounting

Roadmap item 8 asks the kernel to measure each slice with a calibrated invariant time source, to charge task and domain usage with kernel work included, and to verify the counters against a known busy loop. CPU guarantees and limits (item 9) need these counters. Until now NovaOS counted PIT ticks and slices but no time.

## Time source

The kernel uses the time-stamp counter. On the first program's start, before any task runs, the BSP counts TSC cycles while PIT channel 2 counts down 11 932 input clocks in mode 0, about 10 ms. The frequency is cycles × 1 193 182 / 11 932. Port B is restored and the speaker stays off. The arithmetic lives in `nova_abi::time` with host tests.

CPUID leaf 0x8000_0007 reports whether the TSC is invariant, that is constant-rate in every power state and synchronized across the package. The kernel reports the flag. It does not refuse a TSC without it, because QEMU TCG cannot advertise the flag: its TSC follows the host clock and stays usable for measurement. On TCG the calibration found about 1 GHz. The reference server of item 16 must report an invariant TSC. Every charge is the difference of two readings on the same CPU, so no cross-CPU synchronization is assumed. Only the report's elapsed time compares readings across CPUs, and it is read on the BSP.

Without a TSC, or if channel 2 never finishes, CPU time is reported unavailable and every charge is zero.

## What is charged

A task's execution has exactly one owner CPU at a time ([ADR 0079](0079-scheduler-ownership.md)). The interval from a CPU's claim of the execution to its release is charged to the task. The claim and release functions of `TaskAddressSpace` do it, so every path is covered: the BSP's switches, loans to APs, recalls and AP exits. The interval holds the task's user time and the kernel work done while that CPU owns it: its system calls, faults, timer interrupts and the scheduling around them. Kernel work that no task owns is charged to no task. That includes the BSP's idle halts, which follow a release, and the retirement of a task, which follows its last release.

A task keeps its cycles in two atomics. The owner writes the claim time and adds to the total. The residency's release-acquire handoff publishes each add to the next owner. Each CPU also adds what it charged to its own slot of a per-CPU array.

## Domains

At retirement a task's cycles go to its domain's record. Freeing a destroyed domain's record moves its time to its parent, so an ancestor's total never drops when a tenant goes. A domain's CPU time therefore covers its retired tasks, its freed descendants and, when queried, its live tasks up to their last release. CPU time has no guarantee or limit yet; item 9 adds them.

`TASK_DOMAIN_TIME` (69) returns a domain's total time in nanoseconds, with its own time in the auxiliary value. It needs a capability with the read right. It changes nothing, so APs serve it for lent tasks like the other domain queries ([ADR 0119](0119-ap-object-calls.md)).

## Reporting and checks

At the end of each program with domains, the kernel reports:

`CPU time: tasks were charged B us on the BSP and A us on N APs, at most M us on one, of E us elapsed; retired tasks held R us and their domains D us; a 10 ms PIT window measured W us.`

The kernel asserts that the CPUs charged exactly the cycles that retired tasks held, and that the domains hold exactly those cycles. Then it measures another channel-2 window with the calibrated frequency. The harness checks:

- the line is whole;
- no CPU was charged more than the elapsed time;
- the identities hold;
- the window measured 9 to 11 ms.

The four-vCPU guests must charge time on an AP.

The domain supervisor runs the known busy loop: a `compute` task with a fixed checksum workload. It runs the task twice, one after the other, in a fresh tenant and reads the tenant's time after each run. The supervisor and the harness require:

- each run is charged time, and the tenant's own time equals its total;
- the two runs differ by at most 3×;
- the root keeps both runs after the tenant is destroyed.

Then a `busy` task in another tenant must show CPU time while it is still live.

## The adversary's report

Before this milestone, the domain scenario relied on timing. The memory adversary wrote its report, then spun. The supervisor destroyed it after the victim finished. Its report restarts on the BSP, which sometimes reached the console only after the destroy, and the harness failed. This milestone shifted the timing enough to make that common. Now the adversary sends a value on a mailbox after its report, and the supervisor waits for the value before the destroy. The mailbox is created in the victim's domain, so its frame comes from the victim's guarantee, and the adversary still takes every unreserved frame.

## Alternatives

- **PIT ticks per slice.** Ticks have a resolution of 10 ms, are lost while interrupts are masked, and reach only the BSP.
- **HPET.** It is invariant and global, but every read is an MMIO access. That is slow on hardware and an emulated device access under TCG, on every switch.
- **Local APIC timer counts.** Their rate needs calibration too, they stop in deep C-states on older CPUs, and the kernel already uses the timer for preemption.
- **Charging only user time.** A tenant could then shift work into system calls without being charged. Item 8 asks that kernel work be included.
- **Charging domains at every release.** That writes domain records on every switch and needs the kernel lock on paths that do not hold it. Charging at retirement and summing live tasks at query time keeps releases lock-free.

## Threat model

- **Hiding work in the kernel.** A tenant cannot do this: the kernel work done on its behalf while a CPU owns its task is charged to the task.
- **Charging work to another tenant.** A tenant cannot do this either: a charge follows the execution owner, which only the kernel sets, and retirement credits the task's own domain.
- **Losing history by destroying a domain.** Freeing a record moves its time to the parent.
- **Reading other tenants' usage.** `TASK_DOMAIN_TIME` needs a capability with the read right. A tenant can read its own subtree and nothing above it.
- **Contention and preemption on the host.** On a hypervisor, the host preempting a vCPU inside a charged interval inflates the charge. The charge is then the wall time the task held a guest CPU, not cycles it executed. The measured TCG runs differed by up to 1.64× for equal work for this reason.
- **Unprotected time.** The kernel does not yet protect a guaranteed share of CPU time. Item 9 enforces guarantees and limits.

## Acceptance tests

- Host tests: `time::calibration_scales_cycles_by_the_pit_clock`, `time::cycles_convert_to_nanoseconds` and `domains::cpu_time_adds_up_the_subtree_and_stays_with_the_parent`.
- `cargo xtask test-domains`, on one and four vCPUs: the kernel CPU time report, the known busy loop, the root keeping a destroyed tenant's time, a live task's time, and the adversary's report before its teardown.
- `cargo xtask test-tenants`: the kernel report, with time charged on APs.
- Mutations must fail the domain harness when:
  - a task's charge is dropped;
  - the domain charge is dropped;
  - freed domains lose their time;
  - the calibration is halved;
  - claims are not timed;
  - live tasks are left out of the query.
