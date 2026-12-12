# ADR 0131 — Resource manager and tenant lifecycle

Items 2 to 14 of the [tenant-isolation roadmap](../ROADMAP-TENANT-ISOLATION.md) gave domains their memory, CPU, disk space and disk I/O guarantees and limits, and their namespaces. But only test scenarios created domains, and every setting was lost at reboot. This milestone implements roadmap item 15. A resource manager keeps tenants in a configuration on the data volume. At each start it recreates them and starts their workloads from the package store. It creates, changes and destroys tenants on the operator's command, and reports their usage.

## The manager

`run manager` at the boot console starts `manager.elf` from the RAM filesystem. Like the domain supervisor, its first task runs in the system domain and holds the root's capability. It is the only task with the `MANAGER` authority:

- **Console input without waiting.** `TASK_CONSOLE_POLL` returns the next byte or `TASK_EMPTY`. The manager yields between polls, so its tenants run while it waits for a command. The shell's `TASK_READ_CONSOLE` would stop every task on the BSP.
- **Packages in a tenant.** `TASK_DOMAIN_SPAWN_PACKAGE` starts an installed package in the domain of a capability slot. The caller needs the spawn right, the target may be neither the root nor the system domain, and an ordinary package spawn, without a target, is refused. The child takes what every child inherits: console output and the domain calls. It has its domain's namespace as `/data`, and nothing else on the volume.
- **The whole volume.** The manager's own task sees `/data` as the shell does, beside the tenants' namespaces, and may write there (`FILE_WRITE`). The package store at `/data/system` stays read-only to it, as to the shell.

The manager does not share buffers or create mailboxes. `MANAGER` and `FILE_WRITE` are never inherited.

## Configuration

The configuration is the text file `/data/manager/tenants.conf`:

```
nova-tenants 1
owners 1002
capacity 400 40000
tenant web package=workload owner=1000 frames=48:256 cpu=10000:20000 blocks=16:64 io=4:0 records=8
```

- **The header** names the format.
- **`owners`** is the next owner to assign. The manager assigns owners from 1000 and never reuses one, so a destroyed tenant's owner cannot name a new tenant's records.
- **`capacity`** is the device's disk I/O capacity per period, in requests and sectors ([ADR 0130](0130-disk-io.md)).
- **`tenant`** lines name a tenant, its package and its owner, and the settings it has:
  - `frames=G:L` is memory in frames;
  - `cpu=G:L` is CPU time in microseconds per period;
  - `weight=W` is the CPU weight;
  - `blocks=G:L` is disk space in 4 KiB blocks, and `records=L` is a record limit;
  - `io=G:L` and `sectors=G:L` are disk I/O per period, with a zero limit for none.

  A setting that is absent stays at the kernel's default, as a new domain inherits it.

A line the manager cannot read is reported and ignored. An unknown header stops the manager, so that it never overwrites a configuration it does not understand.

**Saving.** Each change is saved before it is reported:

1. The manager writes `tenants.new`.
2. It removes `tenants.conf`.
3. It renames `tenants.new` to `tenants.conf`.

The version-2 volume makes each step atomic ([ADR 0126](0126-volume-format-v2.md)). A save that stops between steps 2 and 3 leaves only `tenants.new`, which the manager reads at its next start.

## Lifecycle

**At start**, the manager creates each configured tenant, in this order:

1. A child of the root.
2. The namespace `/data/tenants/NAME`, created for the tenant's owner if it is missing ([ADR 0128](0128-tenant-namespaces.md)).
3. The memory, CPU, disk space and disk I/O settings.
4. The workload, started with the tenant's name as its argument.

A tenant the kernel refuses is reported and stays in the configuration.

**Commands.** At the prompt `manager> `:

- **`create NAME PACKAGE [SETTING ...]`** starts a tenant and saves it. A refused tenant's domain is destroyed, and the directory its binding created is removed.
- **`set NAME SETTING ...`** applies the settings to the running domain, and saves them only if the kernel took them.
- **`destroy NAME`** destroys the domain, which cancels its tasks, and collects the workload. It saves the configuration without the tenant and then removes every record below `/data/tenants/NAME`.
- **`capacity R S`** sets the disk I/O capacity.
- **`list`** shows each tenant's settings and whether its workload still runs.
- **`usage`** reports each tenant's tasks, frames, CPU time, disk blocks and records, and disk requests and sectors. Disk space is what the tenant's owner holds on the volume, so it persists across reboots. The other counters start at each boot.
- **`quit`** stops the manager. The tenants end with it, as every domain ends with the program that holds the tree. The configuration keeps them for the next start.

## Deviations

- **Started from the console.** The roadmap asks for a resource manager in the system domain. Here the operator starts it with `run manager`, and tenants run while it runs. Starting it at boot needs a boot option or a service supervisor for the console, which is later work.
- **The domains image.** The ordinary console image's RAM catalog already holds four programs, its limit: the shell, hello, the desktop and notes. So the manager ships in the domains image, beside the domain supervisor.
- **No restart policy.** A workload that ends or faults leaves its tenant without tasks; `list` shows it as ended. Restarting it needs a wait that does not block the manager.

## Alternatives

- **Commands as console programs.** `run manager create ...` and similar commands could each change the configuration and exit. But tenants would only run while one command ran. A manager that stays running holds the domain tree that the tenants live in.
- **A binary configuration.** It would be shorter, but the text format can be read and repaired on the volume without NovaOS. It stays small: a few lines per tenant.
- **Names as owners.** Owners are numbers on the volume. Assigning them in the manager, and never reusing them, keeps a destroyed tenant's records from passing to a new tenant with the same name, if their removal stopped.
- **Blocking console reads in a separate task.** A reader task would need a channel to the manager, and the blocking read would still hold the BSP.

## Threat model

- **A tenant's workload.**
  - It cannot start packages or read the console: the calls need `MANAGER` and the program's first task.
  - It cannot reach the configuration: its `/data` is its namespace.
- **The manager.**
  - It holds the root's capability and the whole volume. Its authority is the operator's.
  - It checks at start that the kernel refuses it a package outside a tenant, and stops otherwise.
- **A damaged configuration.** Lines that do not parse are ignored and reported. Settings the kernel refuses leave the tenant stopped. A configuration with an unknown header is never overwritten.
- **An interrupted save.** It leaves the old configuration or the new one, never a mix.
- **An interrupted destroy.**
  - It removes the tenant from the configuration before its records. A stop between the two leaves records of an owner that no tenant has, and no new tenant gets that owner.
  - A removal that fails is reported. The records stay with that unused owner.
- **Out of scope.**
  - Starting at boot.
  - Restarting workloads.
  - Signed configurations.
  - The reference server (item 16).

## Acceptance tests

- **Host test.** `authority::a_tenant_workload_holds_only_its_domain_and_console_output` checks:
  - the manager's child holds only console output and the domain calls;
  - `MANAGER` and `FILE_WRITE` are not inherited.

  The role-call test also covers the manager.
- **`cargo xtask test-namespaces`.** The domain supervisor is refused a package spawn and a console poll.
- **`cargo xtask test-manager`.** The host installs the workload package on an 8 MiB version-2 volume, and three boots of the domains image share that volume:
  1. **First boot.**
     - The manager sets the capacity and creates `web` and `db`.
     - It refuses 8 commands: a duplicate name, an invalid name, a missing package, an overcommitted CPU guarantee, an unknown setting, an overcommitted change, and an unknown tenant for `set` and `destroy`.
     - It changes `web`'s CPU limit and reports usage.
  2. **Second boot.** Both tenants start from the configuration, with the changed limit, and their workloads count their second start. `db` is destroyed with its 3 records.
  3. **Before the third boot,** the host renames the configuration to `tenants.new`, as a save that stopped before its rename leaves it.
  4. **Third boot.** Only `web` starts, for the third time, and a new tenant gets owner 1002.

  **Host checks between and after the boots:**
  - the configuration's lines;
  - no record of a refused or destroyed tenant;
  - `web`'s records and their owner;
  - `web`'s start count of 3;
  - `web`'s quota record;
  - the volume's consistency.

  Each workload checks that it cannot start a package, poll the console or open the configuration.
- **Mutations.** See the milestone record.
