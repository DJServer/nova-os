//! The resource-domain supervisor that the boot console's `run domains`
//! starts (ADR 0094). It holds the root domain's capability, builds two
//! tenants with a subdomain, starts tasks in them, destroys a tenant with a
//! running task and checks that each tenant reaches only its own domain.
//! It also reads the frames charged to each domain as tasks start, grow
//! their heaps and end and as buffers come and go (ADR 0095). Finally it
//! guarantees a victim tenant memory, lets an adversary take every other
//! frame and checks that the victim still gets its guarantee (ADR 0096).
//! It does the same with task slots and domain entries, and checks the
//! limits on grants (ADR 0097). Each created domain's record takes a frame
//! charged to its parent, so the tree grows until memory runs out, and no
//! deeper than its depth limit (ADR 0099). Each task's capability table
//! takes a frame charged to its domain and holds 256 slots (ADR 0100), and
//! each shared buffer's record takes a frame beside its pages, so the
//! supervisor holds more buffers than the former table of two (ADR 0101).
//!
//! The same image runs as a tenant task: `spin` yields until it is
//! cancelled, `heap` grows its heap and then spins, `hog` grows its heap
//! until memory runs out and then spins, `victim` allocates its domain's
//! guarantee, `breeder` creates subdomains until its pool refuses it,
//! `claimant` creates its domain's guaranteed subdomains, `tenant` probes
//! what its member capability allows, and `compute` works out a checksum
//! without a system call, so that its time runs on whichever CPU runs it
//! (ADR 0112).
//!
//! With the argument `namespaces`, it binds tenants to directories of the
//! data volume, and its tasks `alpha`, `beta`, `inner` and `outsider`
//! check what each tenant reaches (ADR 0128). With `disk`, it gives
//! tenants disk quotas, and its tasks `capped`, `filler` and `claimer`
//! check them (ADR 0129).

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_abi::time::CPU_PERIOD_US;
use nova_abi::{
    domains::{DEFAULT_CPU_WEIGHT, MAX_CPU_WEIGHT, Resource, rights},
    user::{COMPUTE_ROUNDS, COMPUTED, checksum},
    user::{
        DISK_BLOCKS, DISK_RECORDS, IO_REQUESTS, IO_SECTORS, MAILBOX_RECEIVE, MAILBOX_SEND,
        TASK_BAD_ARGUMENT, TASK_BUSY, TASK_CANCELLED, TASK_DENIED, TASK_EMPTY, TASK_EXITED,
        TASK_NO_MEMORY, TASK_NOT_FOUND, TASK_OVER_LIMIT, TASK_OVERCOMMIT,
    },
};
use nova_user::{
    console::Console,
    domain::{self, Memory, Quotas, Usage},
    process::{self, Args},
    vfs::{self, Handle},
};

#[cfg(feature = "benchmark")]
#[path = "domains/benchmark.rs"]
mod benchmark;
nova_user::entry!(main);
#[cfg(feature = "cold-io")]
#[path = "domains/cold_io.rs"]
mod cold_io;
#[cfg(any(feature = "task-scale", feature = "benchmark", feature = "cold-io"))]
nova_user::stack_size!(32 * 1024);

/// The supervisor's capability slot for the root domain.
const ROOT: u64 = 0;
/// A tenant's capability slot for its own domain.
const OWN: u64 = 0;

fn main(args: Args<'_>) -> u64 {
    let result = match args.arguments() {
        ["spin"] => spin(),
        ["heap"] => heap(),
        ["hog", report] => hog(report),
        ["victim"] => victim(),
        ["breeder"] => breeder(),
        ["claimant"] => claimant(),
        ["tenant"] => tenant(),
        ["echo", request, reply] => echo(request, reply),
        #[cfg(feature = "home-wake")]
        ["tenants"] if cfg!(feature = "home-wake") => task_scale::home_wake(),
        #[cfg(feature = "task-scale")]
        ["tenants"] if cfg!(feature = "task-scale") => task_scale::run(),
        #[cfg(feature = "fixed-work")]
        ["tenants"] if cfg!(feature = "fixed-work") => fixed_work::run(),
        #[cfg(feature = "fixed-work")]
        ["fixed", ports @ ..] => match ports.try_into() {
            Ok(ports) => fixed_work::worker(ports),
            Err(_) => Err("worker arguments"),
        },
        #[cfg(feature = "task-scale")]
        ["retire"] => Ok(()),
        #[cfg(feature = "task-scale")]
        ["fill", reply, park, index] => task_scale::fill(reply, park, index),
        #[cfg(feature = "task-scale")]
        ["ready", reply, park, index] => task_scale::worker(reply, park, index),
        ["tenants"] => tenants(),
        ["hoarder"] => hoarder(),
        ["grower"] => grower(),
        ["compute"] => compute(),
        ["busy"] => busy(),
        ["burn"] => burn(),
        ["churn"] => churn(),
        ["work"] => work(),
        ["cpu"] => cpu(),
        ["relay", request, reply] => relay(request, reply),
        ["namespaces"] => namespaces(),
        ["alpha"] => alpha(),
        ["beta"] => beta(),
        ["inner"] => inner(),
        ["outsider"] => outsider(),
        ["holder"] => holder(),
        ["disk"] => disk(),
        ["capped"] => capped(),
        ["filler"] => filler(),
        ["claimer"] => claimer(),
        #[cfg(feature = "benchmark")]
        ["io"] if cfg!(feature = "benchmark") => benchmark::run(),
        #[cfg(feature = "storage-progress")]
        ["pulse", slot] => benchmark::pulse(slot),
        #[cfg(feature = "storage-progress")]
        ["cancel-io"] => benchmark::cancel_writer(),
        #[cfg(feature = "storage-progress")]
        ["drain"] => benchmark::drain(),
        #[cfg(feature = "storage-progress")]
        ["recover"] => benchmark::recover(),
        #[cfg(feature = "benchmark")]
        ["latency", input, output] => benchmark::relay(input, output),
        #[cfg(feature = "benchmark")]
        ["storage"] => benchmark::storage(),
        #[cfg(feature = "cold-io")]
        ["io"] if cfg!(feature = "cold-io") => cold_io::run(),
        #[cfg(feature = "cold-io")]
        ["cold"] => cold_io::exercise(false),
        #[cfg(feature = "cold-io")]
        ["compete"] => cold_io::exercise(true),
        ["io"] => io(),
        ["writer", path, start, end] => writer(path, start, end),
        ["remover"] => remover(),
        [] => supervise(),
        _ => Err("unknown role"),
    };
    match result {
        Ok(()) => 0,
        Err(reason) => {
            let _ = writeln!(Console, "Domains: FAILED: {reason}");
            1
        }
    }
}

fn expect<T>(result: Result<T, u64>, what: &'static str) -> Result<T, &'static str> {
    result.map_err(|_| what)
}

fn refused<T>(result: Result<T, u64>, status: u64, what: &'static str) -> Result<(), &'static str> {
    match result {
        Err(actual) if actual == status => Ok(()),
        _ => Err(what),
    }
}

fn usage(slot: u64, what: &'static str) -> Result<Usage, &'static str> {
    expect(domain::query(slot), what)
}

fn memory(slot: u64, what: &'static str) -> Result<Memory, &'static str> {
    expect(domain::memory(slot), what)
}

/// Pages a `heap` tenant task adds to its heap.
const HEAP_PAGES: u64 = 3;
/// The heap directory and leaf that map a small heap (ADR 0106).
const HEAP_TABLES: u64 = 2;
/// Pages of the supervisor's shared buffer.
const BUFFER_PAGES: u64 = 2;
/// The victim tenant's memory guarantee and limit, in frames.
const VICTIM_FRAMES: u64 = 20;

fn quotas(slot: u64, what: &'static str) -> Result<Quotas, &'static str> {
    expect(domain::quotas(slot), what)
}

fn supervise() -> Result<(), &'static str> {
    // The supervisor runs in the system domain, below the root.
    let start = memory(ROOT, "read the root's frames")?;
    let _ = writeln!(Console, "Domains: root holds {} frames.", start.total);
    if start.total == 0 || start.own != 0 {
        return Err("the supervisor's frames are not charged to the system domain");
    }
    let root = usage(ROOT, "query the root")?;
    let _ = writeln!(
        Console,
        "Domains: root holds {} domains and {} task.",
        root.domains, root.tasks
    );
    if (root.domains, root.tasks, root.rights) != (2, 1, rights::ALL) {
        return Err("the root does not hold the system domain and the supervisor");
    }

    // Two tenants under the root and a subdomain in the first.
    let (a, _) = expect(domain::create(ROOT), "create tenant A")?;
    let (b, _) = expect(domain::create(ROOT), "create tenant B")?;
    let (a1, _) = expect(domain::create(a), "create subdomain A1")?;
    let spinner = expect(domain::spawn(a1, "spin"), "spawn into A1")?;
    let prober = expect(domain::spawn(b, "tenant"), "spawn into B")?;
    let tenant_a = usage(a, "query tenant A")?;
    let _ = writeln!(
        Console,
        "Domains: tenant A holds {} domains and {} task.",
        tenant_a.domains, tenant_a.tasks
    );
    if (tenant_a.domains, tenant_a.tasks) != (2, 1) {
        return Err("tenant A does not hold its subdomain and task");
    }
    let frames_a = memory(a, "read tenant A's frames")?;
    let frames_a1 = memory(a1, "read subdomain A1's frames")?;
    let _ = writeln!(
        Console,
        "Domains: tenant A holds {} frames.",
        frames_a.total
    );
    // Tenant A itself holds only A1's record page.
    if frames_a.own != 1 || frames_a1.own + 1 != frames_a.total || frames_a1.own == 0 {
        return Err("tenant A's frames are not charged to its subdomain");
    }

    // Destroying tenant A cancels the task in its subdomain.
    let (tasks, domains) = expect(domain::destroy(a), "destroy tenant A")?;
    let _ = writeln!(
        Console,
        "Domains: destroyed tenant A with {domains} domains and {tasks} task."
    );
    if (tasks, domains) != (1, 2) {
        return Err("destroying tenant A removed the wrong things");
    }
    if expect(domain::wait(spinner), "collect the cancelled task")? != TASK_CANCELLED {
        return Err("the task in A1 was not cancelled");
    }
    refused(
        domain::query(a1),
        TASK_NOT_FOUND,
        "the A1 capability survived",
    )?;
    let _ = writeln!(Console, "Domains: capabilities of tenant A are stale.");

    // Tenant B checks its own capability while the supervisor waits.
    if expect(domain::wait(prober), "wait for tenant B")? != TASK_EXITED {
        return Err("the tenant task failed");
    }
    let (tasks, domains) = expect(domain::destroy(b), "destroy tenant B")?;
    if (tasks, domains) != (0, 1) {
        return Err("destroying tenant B removed the wrong things");
    }

    if memory(ROOT, "read the root after tenant B")?.total != start.total {
        return Err("frames remain charged after tenants A and B");
    }

    // A new tenant reuses the freed slots and frames, and its task's heap
    // is charged to it.
    let (c, _) = expect(domain::create(ROOT), "create tenant C")?;
    let again = expect(domain::spawn(c, "heap"), "spawn into C")?;
    let mut grown = memory(c, "read tenant C's frames")?;
    for _ in 0..100_000 {
        if grown.total != frames_a1.total {
            break;
        }
        domain::yield_now();
        grown = memory(c, "read tenant C's frames")?;
    }
    let _ = writeln!(Console, "Domains: tenant C grew to {} frames.", grown.total);
    if grown.total != frames_a1.total + HEAP_PAGES + HEAP_TABLES || grown.own != grown.total {
        return Err("tenant C's heap is not charged to it");
    }
    let (tasks, _) = expect(domain::destroy(c), "destroy tenant C")?;
    if tasks != 1 || expect(domain::wait(again), "collect C")? != TASK_CANCELLED {
        return Err("tenant C was not torn down");
    }
    let _ = writeln!(Console, "Domains: tenant C reused the freed resources.");

    // A shared buffer and its record page are charged to its creator's
    // domain.
    let buffer = expect(domain::create_buffer(BUFFER_PAGES), "create a buffer")?;
    let with_buffer = memory(ROOT, "read the root with a buffer")?;
    let _ = writeln!(
        Console,
        "Domains: a {BUFFER_PAGES}-page buffer raised the root to {} frames.",
        with_buffer.total
    );
    if with_buffer.total != start.total + BUFFER_PAGES + 1 {
        return Err("the buffer is not charged to the system domain");
    }
    buffers(with_buffer.total)?;
    expect(domain::destroy_buffer(buffer), "destroy the buffer")?;

    refused(domain::destroy(ROOT), TASK_DENIED, "the root was destroyed")?;
    let root = usage(ROOT, "query the root at the end")?;
    if (root.domains, root.tasks) != (2, 1) {
        return Err("domains or tasks remain after teardown");
    }
    let _ = writeln!(
        Console,
        "Domains: the root is permanent; only the system domain remains."
    );
    guarantees(start)?;
    objects()?;
    scale(start)?;
    depth()?;
    crowd()?;
    mail()?;
    mail_guarantee()?;
    computed()?;
    relayed()?;
    timed()?;
    limited()?;
    let end = memory(ROOT, "read the root's frames at the end")?;
    let _ = writeln!(Console, "Domains: root holds {} frames again.", end.total);
    if end != start {
        return Err("frames remain charged after teardown");
    }
    Ok(())
}

/// Work out the checksum at run time without a system call and compare it
/// with the precomputed one. Timer slices move the task between CPUs, so a
/// lost or corrupted register shows as a wrong checksum.
fn compute() -> Result<(), &'static str> {
    if checksum(core::hint::black_box(COMPUTE_ROUNDS)) != COMPUTED {
        return Err("a computed checksum differs");
    }
    Ok(())
}

/// Requests the supervisor sends a `relay` task.
const RELAY_REQUESTS: u64 = 8;

/// The first value the supervisor sends a relay task.
const RELAY_BASE: u64 = 100;

/// Answer [`RELAY_REQUESTS`] requests on mailbox `request` with the value
/// plus one on mailbox `reply`, waiting while the request mailbox is empty
/// and yielding while the reply mailbox is full. Then wait on the request
/// mailbox until the supervisor destroys it (ADR 0114).
fn relay(request: &str, reply: &str) -> Result<(), &'static str> {
    let request = request.parse().map_err(|_| "parse the request handle")?;
    let reply = reply.parse().map_err(|_| "parse the reply handle")?;
    for _ in 0..RELAY_REQUESTS {
        let value = loop {
            match domain::wait_receive(request) {
                Ok(value) => break value,
                // The supervisor grants the mailboxes after the spawn.
                Err(TASK_EMPTY | TASK_DENIED) => domain::yield_now(),
                Err(_) => return Err("receive a relay request"),
            }
        };
        loop {
            match domain::send(reply, value + 1) {
                Ok(()) => break,
                Err(TASK_BUSY | TASK_DENIED) => domain::yield_now(),
                Err(_) => return Err("send a relay reply"),
            }
        }
    }
    refused(
        domain::wait_receive(request),
        TASK_NOT_FOUND,
        "the relay's last wait outlived its mailbox",
    )
}

/// Exchange [`RELAY_REQUESTS`] requests and replies with a `relay` task in
/// a tenant. With idle APs, the relay's mailbox calls and yields are served
/// on the AP that runs it (ADR 0113). Both sides wait for values instead of
/// polling, and the relay's last wait ends when its mailbox goes (ADR 0114).
fn relayed() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the relay tenant")?;
    expect(
        domain::configure_resource(Resource::Mailboxes, tenant, 0, TENANT_MAILBOXES),
        "limit the relay tenant's mailboxes",
    )?;
    let request = expect(domain::create_mailbox(tenant), "create the relay request")?;
    let reply = expect(domain::create_mailbox(tenant), "create the relay reply")?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "relay {request} {reply}").map_err(|_| "format the relay line")?;
    let relay = expect(domain::spawn(tenant, line.as_str()), "spawn the relay task")?;
    expect(
        domain::grant_mailbox(reply, relay, MAILBOX_SEND),
        "grant the relay its reply mailbox",
    )?;
    expect(
        domain::grant_mailbox(request, relay, MAILBOX_RECEIVE),
        "grant the relay its request mailbox",
    )?;
    for round in 0..RELAY_REQUESTS {
        let value = RELAY_BASE + round;
        loop {
            match domain::send(request, value) {
                Ok(()) => break,
                Err(TASK_BUSY) => domain::yield_now(),
                Err(_) => return Err("send a relay request"),
            }
        }
        if wait_value(reply)? != value + 1 {
            return Err("the relay answered wrongly");
        }
    }
    // Once the relay waits on its request mailbox, every other task waits,
    // so a wait that no task can answer ends empty, and the relay is the
    // request mailbox's one waiter.
    let idle = expect(domain::create_mailbox(ROOT), "create the idle mailbox")?;
    refused(
        domain::wait_receive(idle),
        TASK_EMPTY,
        "a wait no task can answer did not end",
    )?;
    refused(
        domain::wait_receive(request),
        TASK_BUSY,
        "a second task waited on a mailbox",
    )?;
    expect(
        domain::destroy_mailbox(request),
        "destroy the relay's request mailbox",
    )?;
    expect(domain::destroy_mailbox(idle), "destroy the idle mailbox")?;
    if expect(domain::wait(relay), "collect the relay task")? != TASK_EXITED {
        return Err("the relay task failed");
    }
    let (tasks, domains) = expect(domain::destroy(tenant), "destroy the relay tenant")?;
    if (tasks, domains) != (0, 1) {
        return Err("the relay tenant was not torn down");
    }
    let _ = writeln!(
        Console,
        "Domains: a relay task answered {RELAY_REQUESTS} requests through its tenant's mailboxes."
    );
    let _ = writeln!(
        Console,
        "Domains: a wait no task could answer ended empty, and destroying a mailbox ended the relay's wait."
    );
    Ok(())
}

/// Yields between the supervisor's steps on a `busy` task, each a chance
/// for an idle AP to take one of its slices.
const BUSY_YIELDS: usize = 50;

/// Compute without a system call until the domain is destroyed, which
/// cancels this task.
fn busy() -> Result<(), &'static str> {
    let mut rounds: u64 = 1;
    loop {
        rounds = core::hint::black_box(checksum(core::hint::black_box(rounds) & 0xff) | 1);
    }
}

/// Run two `compute` tasks in a tenant and collect them. With idle APs they
/// compute beside the supervisor (ADR 0112). Then change and cancel a
/// `busy` task while idle APs keep taking its slices, so that the kernel
/// must take it back from an AP to map and unmap a buffer in its address
/// space and to retire it.
fn computed() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the compute tenant")?;
    let first = expect(domain::spawn(tenant, "compute"), "spawn the first computer")?;
    let second = expect(
        domain::spawn(tenant, "compute"),
        "spawn the second computer",
    )?;
    for task in [first, second] {
        if expect(domain::wait(task), "collect a computer")? != TASK_EXITED {
            return Err("a compute task failed");
        }
    }
    let worker = expect(domain::spawn(tenant, "busy"), "spawn the busy task")?;
    for _ in 0..BUSY_YIELDS {
        domain::yield_now();
    }
    let buffer = expect(domain::create_buffer(1), "create the busy task's buffer")?;
    for _ in 0..BUSY_YIELDS {
        domain::yield_now();
    }
    expect(
        domain::grant_buffer(worker, buffer),
        "grant the busy task a buffer",
    )?;
    for _ in 0..BUSY_YIELDS {
        domain::yield_now();
    }
    expect(
        domain::destroy_buffer(buffer),
        "revoke the busy task's buffer",
    )?;
    for _ in 0..BUSY_YIELDS {
        domain::yield_now();
    }
    let (tasks, domains) = expect(domain::destroy(tenant), "destroy the compute tenant")?;
    if (tasks, domains) != (1, 1)
        || expect(domain::wait(worker), "collect the busy task")? != TASK_CANCELLED
    {
        return Err("the compute tenant was not torn down");
    }
    let _ = writeln!(
        Console,
        "Domains: two tenant tasks computed matching checksums."
    );
    Ok(())
}

/// Run the same known busy loop, a `compute` task, twice in a fresh tenant
/// and read the tenant's CPU time after each (ADR 0121). Equal work must
/// be charged about equal time wherever it ran, and the root must keep the
/// tenant's time once the tenant is gone.
fn timed() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the timed tenant")?;
    let fresh = expect(domain::time(tenant), "read a new tenant's CPU time")?;
    if fresh != (domain::Time { total: 0, own: 0 }) {
        return Err("a new tenant has CPU time");
    }
    let mut used = [0_u64; 2];
    let mut before = 0;
    for share in &mut used {
        let task = expect(domain::spawn(tenant, "compute"), "spawn a timed computer")?;
        if expect(domain::wait(task), "collect a timed computer")? != TASK_EXITED {
            return Err("a timed compute task failed");
        }
        let now = expect(domain::time(tenant), "read the timed tenant's CPU time")?;
        if now.own != now.total || now.total <= before {
            return Err("the timed tenant was not charged its task's time");
        }
        *share = now.total - before;
        before = now.total;
    }
    let (least, most) = (used[0].min(used[1]), used[0].max(used[1]));
    // Under TCG the host may preempt a vCPU's thread inside a charged
    // interval, so the bound is loose.
    if most > 3 * least {
        return Err("equal work was charged unequal CPU time");
    }
    let root = expect(domain::time(ROOT), "read the root's CPU time")?;
    if root.total < before {
        return Err("the root's CPU time misses its tenant's");
    }
    if expect(domain::destroy(tenant), "destroy the timed tenant")? != (0, 1) {
        return Err("the timed tenant was not torn down");
    }
    let after = expect(domain::time(ROOT), "read the root's CPU time again")?;
    // A live task's time shows before it retires.
    let (spinning, _) = expect(domain::create(ROOT), "create the spinning tenant")?;
    let spinner = expect(domain::spawn(spinning, "busy"), "spawn the timed busy task")?;
    // A BSP yield does not imply an AP timer tick. Require publication
    // within one actual scheduling period while the spinner is still live.
    let start = expect(domain::clock(), "start live time check")?;
    let live = loop {
        let sample = expect(
            domain::time(spinning),
            "read the spinning tenant's CPU time",
        )?
        .total;
        let elapsed = expect(domain::clock(), "finish live time check")?.saturating_sub(start);
        if elapsed > CPU_PERIOD_US * 1000 {
            return Err("live CPU charge missed a period");
        }
        if sample != 0 {
            break sample;
        }
        domain::yield_now();
    };
    if expect(domain::destroy(spinning), "destroy the spinning tenant")? != (1, 1)
        || expect(domain::wait(spinner), "collect the timed busy task")? != TASK_CANCELLED
    {
        return Err("the spinning tenant was not torn down");
    }
    if after.total < root.total || after.own < root.own + before {
        return Err("the root lost its tenant's CPU time");
    }
    let _ = writeln!(
        Console,
        "Domains: two equal compute tasks were charged {} us and {} us of CPU time; the root kept {} us after their tenant went.",
        used[0] / 1000,
        used[1] / 1000,
        before / 1000,
    );
    let _ = writeln!(
        Console,
        "Domains: a live busy task showed {} us of CPU time before its tenant went.",
        live / 1000,
    );
    Ok(())
}

/// The CPU limit of the `limited` tenant, in microseconds per period: a
/// fifth of one CPU.
const LIMITED_US: u64 = 20_000;
/// A `burn` task's work, in `compute` workloads.
const BURN_COMPUTES: u64 = 5;

/// Work out the compute checksum [`BURN_COMPUTES`] times: a fixed amount of
/// CPU work without system calls.
fn burn() -> Result<(), &'static str> {
    for _ in 0..BURN_COMPUTES {
        compute()?;
    }
    Ok(())
}

/// Run two `burn` tasks below a tenant whose CPU limit is a fifth of one
/// CPU, while the supervisor waits for them, so that nothing else runs,
/// and check that the tenant's CPU time per period stayed near its limit
/// (ADR 0122).
fn limited() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the limited tenant")?;
    refused(
        domain::configure_cpu(tenant, 2 * LIMITED_US, LIMITED_US),
        TASK_BAD_ARGUMENT,
        "a CPU guarantee above its limit was accepted",
    )?;
    let capacity = expect(domain::cpu_quotas(ROOT), "read the CPU capacity")?.limit;
    refused(
        domain::configure_cpu(tenant, capacity, capacity),
        TASK_OVERCOMMIT,
        "the system domain's CPU reserve was guaranteed away",
    )?;
    expect(
        domain::configure_cpu(tenant, 0, LIMITED_US),
        "limit the tenant's CPU time",
    )?;
    let quotas = expect(domain::cpu_quotas(tenant), "read the tenant's CPU quotas")?;
    if (quotas.guarantee, quotas.limit) != (0, LIMITED_US) {
        return Err("the tenant's CPU quotas differ");
    }
    // The tasks run in a subdomain, which the tenant's limit bounds too.
    let (below, _) = expect(domain::create(tenant), "create the limited subdomain")?;
    let start = expect(domain::clock(), "read the clock")?;
    let first = expect(domain::spawn(below, "burn"), "spawn a limited burn task")?;
    let second = expect(domain::spawn(below, "burn"), "spawn a limited burn task")?;
    for task in [first, second] {
        if expect(domain::wait(task), "collect a limited burn task")? != TASK_EXITED {
            return Err("a limited burn task failed");
        }
    }
    let elapsed = expect(domain::clock(), "read the clock")? - start;
    let used = expect(domain::time(tenant), "read the limited tenant's time")?.total;
    if expect(domain::destroy(tenant), "destroy the limited tenant")? != (0, 2) {
        return Err("the limited tenant was not torn down");
    }
    let _ = writeln!(
        Console,
        "Domains: a tenant limited to {} ms per {} ms used {} us of CPU time in {} us.",
        LIMITED_US / 1000,
        CPU_PERIOD_US / 1000,
        used / 1000,
        elapsed / 1000,
    );
    // At most the limit in every period the run touched, plus what a task
    // runs past the limit before its CPU notices: a tick or a slice for
    // each of the two tasks in each period.
    let periods = elapsed / (CPU_PERIOD_US * 1000) + 1;
    if used > periods * (LIMITED_US + 2 * 10_000) * 1000 {
        return Err("the limited tenant passed its CPU limit");
    }
    Ok(())
}

/// The CPU time per period guaranteed to the victim of the CPU scenario
/// for each of its tasks: seven tenths of one CPU (ADR 0123). With one
/// task, more than strict alternation with other tasks gives it; with two,
/// more than one CPU gives them.
const VICTIM_US: u64 = 70_000;

/// Spinning tasks per CPU in the CPU scenario's adversary, at most
/// [`MAX_SPINNERS`] in all.
const SPINNERS_PER_CPU: u64 = 8;
const MAX_SPINNERS: usize = 64;

/// The checksums the CPU scenario's victim works out: several periods of
/// its guarantee.
const VICTIM_COMPUTES: u64 = 30;

/// The longest a CPU runs a task before it notices a period's start or a
/// task that is entitled: a BSP tick or an AP slice.
const SLICE_US: u64 = 10_000;

/// Work out the compute checksum until the domain is destroyed, without a
/// system call, so that only a timer takes the CPU back.
fn churn() -> Result<(), &'static str> {
    loop {
        compute()?;
    }
}

/// Work out the compute checksum [`VICTIM_COMPUTES`] times.
fn work() -> Result<(), &'static str> {
    for _ in 0..VICTIM_COMPUTES {
        compute()?;
    }
    Ok(())
}

/// Guarantee a victim tenant seven tenths of one CPU per task, let an
/// adversary tenant spin eight tasks per CPU with no guarantee, run one
/// task of fixed work in a subdomain of the victim, two with more than one
/// CPU, while the supervisor waits for them, and check that the victim got
/// its guarantee in each period (ADR 0123).
fn cpu() -> Result<(), &'static str> {
    let supply = expect(domain::cpu_quotas(ROOT), "read the CPU capacity")?;
    let capacity = supply.limit;
    let cpus = capacity / CPU_PERIOD_US;
    let workers = cpus.min(2);
    let guarantee = VICTIM_US * workers;
    let (victim, _) = expect(domain::create(ROOT), "create the CPU victim")?;
    if supply.guarantee < capacity {
        refused(
            domain::configure_cpu(victim, supply.guarantee, capacity),
            TASK_OVERCOMMIT,
            "observer backed a CPU guarantee",
        )?;
    }
    writeln!(
        Console,
        "CPU supply: {} of {capacity} us.",
        supply.guarantee
    )
    .map_err(|_| "report supply")?;
    expect(
        domain::configure_cpu(victim, guarantee, capacity),
        "guarantee the victim CPU time",
    )?;
    // The guarantee covers the victim's subdomains too.
    let (below, _) = expect(domain::create(victim), "create the victim's subdomain")?;
    let (adversary, _) = expect(domain::create(ROOT), "create the CPU adversary")?;
    let spinners = (SPINNERS_PER_CPU * cpus).min(MAX_SPINNERS as u64);
    let mut ids = [0; MAX_SPINNERS];
    for id in &mut ids[..spinners as usize] {
        *id = expect(domain::spawn(adversary, "churn"), "spawn a spinning task")?;
    }
    let before = expect(domain::time(adversary), "read the adversary's time")?.total;
    let start = expect(domain::clock(), "read the clock")?;
    let mut tasks = [0; 2];
    for task in &mut tasks[..workers as usize] {
        *task = expect(domain::spawn(below, "work"), "spawn a victim's task")?;
    }
    for &task in &tasks[..workers as usize] {
        if expect(domain::wait(task), "wait for a victim's task")? != TASK_EXITED {
            return Err("a victim's task failed");
        }
    }
    let elapsed = expect(domain::clock(), "read the clock")? - start;
    let used = expect(domain::time(victim), "read the victim's time")?.total;
    let rival = expect(domain::time(adversary), "read the adversary's time")?.total - before;
    #[cfg(feature = "period-probe")]
    {
        let mut load = [0; 4];
        #[cfg(feature = "cpu-demand")]
        let load = &mut load[..workers as usize];
        #[cfg(not(feature = "cpu-demand"))]
        let load = &mut load[..];
        for task in load.iter_mut() {
            *task = expect(domain::spawn(below, "churn"), "period load")?;
        }
        let start = expect(domain::clock(), "start")? + 200_000_000;
        let end = start + 1_500_000_000;
        expect(domain::observe(victim, start, end), "arm CPU")?;
        expect(domain::observe(below, start, end), "arm CPU child")?;
        while expect(domain::clock(), "load time")? < end {
            domain::yield_now();
        }
        #[cfg(feature = "cpu-demand")]
        writeln!(Console, "CPU demand: {} sustained workers.", load.len())
            .map_err(|_| "report demand")?;
        let count = expect(domain::observe(victim, 0, 0), "CPU periods")?;
        if count < 10 || expect(domain::observe(below, 0, 0), "child periods")? != count {
            return Err("short CPU run");
        }
        if expect(domain::destroy(below), "stop period load")? != (load.len() as u64, 1) {
            return Err("period teardown");
        }
        for &id in load.iter() {
            if expect(domain::wait(id), "collect period load")? != TASK_CANCELLED {
                return Err("period worker");
            }
        }
    }
    if expect(domain::destroy(adversary), "destroy the CPU adversary")? != (spinners, 1) {
        return Err("the CPU adversary was not torn down");
    }
    for &id in &ids[..spinners as usize] {
        if expect(domain::wait(id), "collect a spinning task")? != TASK_CANCELLED {
            return Err("a spinning task was not cancelled");
        }
    }
    if expect(domain::destroy(victim), "destroy the CPU victim")?
        != (0, if cfg!(feature = "period-probe") { 1 } else { 2 })
    {
        return Err("the CPU victim was not torn down");
    }
    let _ = writeln!(
        Console,
        "CPU: a victim guaranteed {} ms per {} ms used {} us of CPU time with {workers} tasks in {} us beside {spinners} spinning tasks on {cpus} CPUs, which used {} us meanwhile.",
        guarantee / 1000,
        CPU_PERIOD_US / 1000,
        used / 1000,
        elapsed / 1000,
        rival / 1000,
    );
    // Every full period gives the victim its guarantee. A period starts at
    // the first tick or slice end after the last one ended, so it lasts at
    // most a period and a slice, and a window holds at least one period
    // fewer than fit in it whole.
    let periods = elapsed / ((CPU_PERIOD_US + SLICE_US) * 1000);
    // The harness requires the whole guarantee where the host can give
    // it; the supervisor requires three quarters everywhere.
    if 4 * used < 3 * periods.saturating_sub(1) * guarantee * 1000 {
        return Err("the victim did not get its CPU guarantee");
    }
    fixed_work_weights(cpus)?;
    weights(cpus)?;
    sets(cpus)
}

/// The CPU weights of the light and the heavy tenant in the CPU scenario.
const LIGHT_WEIGHT: u64 = 100;
const HEAVY_WEIGHT: u64 = 300;

/// Set up the same two competing groups for each weight measurement.
fn weighted_groups(cpus: u64, ids: &mut [u64]) -> Result<(u64, u64, u64, u64, u64), &'static str> {
    let (light, _) = expect(domain::create(ROOT), "create the light tenant")?;
    let (heavy, _) = expect(domain::create(ROOT), "create the heavy tenant")?;
    refused(
        domain::cpu_weight(heavy, MAX_CPU_WEIGHT + 1),
        TASK_BAD_ARGUMENT,
        "a CPU weight above the largest was accepted",
    )?;
    if expect(
        domain::cpu_weight(light, 0),
        "read the light tenant's weight",
    )? != DEFAULT_CPU_WEIGHT
        || expect(
            domain::cpu_weight(light, LIGHT_WEIGHT),
            "weigh the light tenant",
        )? != LIGHT_WEIGHT
        || expect(
            domain::cpu_weight(heavy, HEAVY_WEIGHT),
            "weigh the heavy tenant",
        )? != HEAVY_WEIGHT
    {
        return Err("the tenants' CPU weights differ");
    }
    let spinners = (2 * cpus).min(MAX_SPINNERS as u64);
    let workers = cpus.min(MAX_SPINNERS as u64 / 2);
    for id in &mut ids[..spinners as usize] {
        *id = expect(domain::spawn(light, "churn"), "spawn a light spinning task")?;
    }
    // The weights compare the tenants, where the tasks' paths part.
    let (below, _) = expect(domain::create(heavy), "create the heavy subdomain")?;
    Ok((light, heavy, below, spinners, workers))
}

/// Keep the original launch-to-last-exit interval for comparison.
#[inline(never)]
fn fixed_work_weights(cpus: u64) -> Result<(), &'static str> {
    let mut ids = [0; MAX_SPINNERS];
    let (light, heavy, below, spinners, workers) = weighted_groups(cpus, &mut ids)?;
    let light_before = expect(domain::time(light), "read the light tenant's time")?.total;
    let start = expect(domain::clock(), "read the clock")?;
    let mut tasks = [0; MAX_SPINNERS / 2];
    for task in &mut tasks[..workers as usize] {
        *task = expect(domain::spawn(below, "work"), "spawn a heavy task")?;
    }
    for &task in &tasks[..workers as usize] {
        if expect(domain::wait(task), "wait for a heavy task")? != TASK_EXITED {
            return Err("a heavy task failed");
        }
    }
    let elapsed = expect(domain::clock(), "read the clock")? - start;
    let light_used =
        expect(domain::time(light), "read the light tenant's time")?.total - light_before;
    let heavy_used = expect(domain::time(heavy), "read the heavy tenant's time")?.total;
    if expect(domain::destroy(light), "destroy the light tenant")? != (spinners, 1)
        || expect(domain::destroy(heavy), "destroy the heavy tenant")? != (0, 2)
    {
        return Err("the weighted tenants were not torn down");
    }
    for &id in &ids[..spinners as usize] {
        if expect(domain::wait(id), "collect a light spinning task")? != TASK_CANCELLED {
            return Err("a light spinning task was not cancelled");
        }
    }
    let _ = writeln!(
        Console,
        "CPU fixed: tenants weighted {LIGHT_WEIGHT} and {HEAVY_WEIGHT} used {} us and {} us of CPU time in {} us with {spinners} and {workers} tasks on {cpus} CPUs.",
        light_used / 1000,
        heavy_used / 1000,
        elapsed / 1000,
    );
    Ok(())
}

/// Sample continuously runnable groups twice with their weights reversed.
/// Keep the original fixed-work latency scenario as a separate observation.
#[inline(never)]
fn weights(cpus: u64) -> Result<(), &'static str> {
    let mut ids = [0; MAX_SPINNERS];
    let (light, heavy, below, spinners, workers) = weighted_groups(cpus, &mut ids)?;
    let mut tasks = [0; MAX_SPINNERS / 2];
    for task in &mut tasks[..workers as usize] {
        *task = expect(domain::spawn(below, "churn"), "spawn a heavy task")?;
    }
    // Both groups stay runnable throughout the measured interval. Fixed
    // work includes a serial launch ramp and a tail of idle workers.
    let sample = || -> Result<(u64, u64, u64), &'static str> {
        let wait = |duration| -> Result<(), &'static str> {
            let start = expect(domain::clock(), "weight clock")?;
            while expect(domain::clock(), "weight clock")? - start < duration {
                domain::yield_now();
            }
            Ok(())
        };
        wait(300_000_000)?;
        let read = || -> Result<(u64, u64, u64), &'static str> {
            Ok((
                expect(domain::time(light), "light time")?.total,
                expect(domain::time(heavy), "heavy time")?.total,
                expect(domain::clock(), "weight clock")?,
            ))
        };
        let (l, h, t) = read()?;
        wait(2_000_000_000)?;
        let (ll, hh, tt) = read()?;
        Ok((ll - l, hh - h, tt - t))
    };
    let (light_used, heavy_used, elapsed) = sample()?;
    expect(domain::cpu_weight(light, HEAVY_WEIGHT), "reverse light")?;
    expect(domain::cpu_weight(heavy, LIGHT_WEIGHT), "reverse heavy")?;
    let (first, second, window) = sample()?;
    writeln!(
        Console,
        "CPU reverse: {} {} {}.",
        first / 1000,
        second / 1000,
        window / 1000
    )
    .map_err(|_| "console")?;
    if expect(domain::destroy(light), "destroy the light tenant")? != (spinners, 1)
        || expect(domain::destroy(heavy), "destroy the heavy tenant")? != (workers, 2)
    {
        return Err("the weighted tenants were not torn down");
    }
    for &id in ids[..spinners as usize]
        .iter()
        .chain(&tasks[..workers as usize])
    {
        if expect(domain::wait(id), "collect a weighted task")? != TASK_CANCELLED {
            return Err("a light spinning task was not cancelled");
        }
    }
    let _ = writeln!(
        Console,
        "CPU: tenants weighted {LIGHT_WEIGHT} and {HEAVY_WEIGHT} used {} us and {} us of CPU time in {} us with {spinners} and {workers} tasks on {cpus} CPUs.",
        light_used / 1000,
        heavy_used / 1000,
        elapsed / 1000,
    );
    Ok(())
}

/// The hardware threads per core that the CPU set scenario assumes: the
/// harness starts its guests with two.
const THREADS_PER_CORE: u64 = 2;
/// The spinning tenant's CPU time, in nanoseconds, before the set is
/// given, so that its tasks run on every AP first.
const CROWD_WARMUP_NS: u64 = 50_000_000;

/// Let a crowd tenant spin eight tasks per CPU, then dedicate a quarter of
/// the cores to an owner tenant, which runs one task of fixed work per core
/// in a subdomain, half the set's threads, so that the rest of the set
/// idles beside the crowd. The kernel counts every task start on an AP by
/// whether the CPU allowed it, and the harness checks the counts and the
/// set's threads (ADR 0125). With one CPU no core can be dedicated.
fn sets(cpus: u64) -> Result<(), &'static str> {
    let cores = cpus / 4;
    let (crowd, _) = expect(domain::create(ROOT), "create the crowd tenant")?;
    let (owner, _) = expect(domain::create(ROOT), "create the owner tenant")?;
    if cores == 0 {
        refused(
            domain::cpu_set(owner, 1),
            TASK_BUSY,
            "a core was dedicated beside the BSP alone",
        )?;
        if expect(domain::destroy(owner), "destroy the owner tenant")? != (0, 1)
            || expect(domain::destroy(crowd), "destroy the crowd tenant")? != (0, 1)
        {
            return Err("the set tenants were not torn down");
        }
        let _ = writeln!(Console, "CPU: no core can be dedicated on {cpus} CPUs.");
        return Ok(());
    }
    refused(
        domain::cpu_set(owner, cores),
        TASK_OVERCOMMIT,
        "a set beyond the tenant's guarantee was accepted",
    )?;
    let threads = THREADS_PER_CORE * cores;
    let excess = threads * CPU_PERIOD_US + 1;
    expect(
        domain::configure_cpu(owner, excess, cpus * CPU_PERIOD_US),
        "reserve before narrowing placement",
    )?;
    refused(
        domain::cpu_set(owner, cores),
        TASK_OVERCOMMIT,
        "a narrower set than the guarantee was accepted",
    )?;
    expect(
        domain::configure_cpu(owner, threads * CPU_PERIOD_US, cpus * CPU_PERIOD_US),
        "guarantee the owner its set",
    )?;
    let spinners = (SPINNERS_PER_CPU * cpus).min(MAX_SPINNERS as u64);
    let mut ids = [0; MAX_SPINNERS];
    for id in &mut ids[..spinners as usize] {
        *id = expect(domain::spawn(crowd, "churn"), "spawn a crowd spinning task")?;
    }
    while expect(domain::time(crowd), "read the crowd's time")?.total < CROWD_WARMUP_NS {
        domain::yield_now();
    }
    // The set is given while the crowd runs on every AP.
    if expect(domain::cpu_set(owner, cores), "dedicate the owner's cores")? != threads {
        return Err("the set does not hold every thread of its cores");
    }
    refused(
        domain::cpu_set(owner, cores),
        TASK_BAD_ARGUMENT,
        "a second set was given",
    )?;
    refused(
        domain::configure_cpu(owner, excess, cpus * CPU_PERIOD_US),
        TASK_OVERCOMMIT,
        "a guarantee larger than the active set was accepted",
    )?;
    let (below, _) = expect(domain::create(owner), "create the owner subdomain")?;
    let crowd_before = expect(domain::time(crowd), "read the crowd's time")?.total;
    let start = expect(domain::clock(), "read the clock")?;
    let mut tasks = [0; MAX_SPINNERS / 2];
    for task in &mut tasks[..cores as usize] {
        *task = expect(domain::spawn(below, "work"), "spawn an owner task")?;
    }
    for &task in &tasks[..cores as usize] {
        if expect(domain::wait(task), "wait for an owner task")? != TASK_EXITED {
            return Err("an owner task failed");
        }
    }
    let elapsed = expect(domain::clock(), "read the clock")? - start;
    let crowd_used = expect(domain::time(crowd), "read the crowd's time")?.total - crowd_before;
    let owner_used = expect(domain::time(owner), "read the owner's time")?.total;
    if expect(domain::cpu_set(owner, 0), "release the owner's cores")? != 0 {
        return Err("a released set kept CPUs");
    }
    if expect(domain::cpu_set(owner, cores), "dedicate the cores again")? != threads {
        return Err("released cores could not be dedicated again");
    }
    if expect(domain::destroy(owner), "destroy the owner tenant")? != (0, 2)
        || expect(domain::destroy(crowd), "destroy the crowd tenant")? != (spinners, 1)
    {
        return Err("the set tenants were not torn down");
    }
    for &id in &ids[..spinners as usize] {
        if expect(domain::wait(id), "collect a crowd spinning task")? != TASK_CANCELLED {
            return Err("a crowd spinning task was not cancelled");
        }
    }
    let _ = writeln!(
        Console,
        "CPU: a tenant with {threads} dedicated CPUs used {} us of CPU time with {cores} tasks in {} us beside {spinners} spinning tasks, which used {} us.",
        owner_used / 1000,
        elapsed / 1000,
        crowd_used / 1000,
    );
    Ok(())
}

/// Yield until the domain is destroyed, which cancels this task.
fn spin() -> Result<(), &'static str> {
    loop {
        domain::yield_now();
    }
}

/// Guarantee a victim memory, let an adversary take every other frame and
/// check that the victim still gets its guarantee (ADR 0096). `start` is
/// what the supervisor's own tasks hold, which the system domain is
/// guaranteed.
fn guarantees(start: Memory) -> Result<(), &'static str> {
    let root = quotas(ROOT, "read the root's quotas")?;
    let capacity = root.limit;
    let _ = writeln!(
        Console,
        "Domains: the tree holds at most {capacity} frames."
    );
    if root.guarantee != capacity || capacity < start.total + VICTIM_FRAMES {
        return Err("the root's quotas are not the capacity");
    }
    let (victim, _) = expect(domain::create(ROOT), "create the victim")?;
    let (adversary, _) = expect(domain::create(ROOT), "create the adversary")?;
    let defaults = quotas(adversary, "read a new domain's quotas")?;
    if (defaults.guarantee, defaults.limit) != (0, capacity) {
        return Err("a new domain has the wrong defaults");
    }
    refused(
        domain::configure(victim, VICTIM_FRAMES + 1, VICTIM_FRAMES),
        TASK_BAD_ARGUMENT,
        "a guarantee above its limit was accepted",
    )?;
    expect(
        domain::configure(victim, VICTIM_FRAMES, VICTIM_FRAMES),
        "guarantee the victim",
    )?;
    // The system domain, the two records charged to the root and the victim
    // leave this much to guarantee.
    let held = memory(ROOT, "read the root with two tenants")?.total;
    if held != start.total + 2 {
        return Err("the tenants' records are not charged to the root");
    }
    let spare = capacity - held - VICTIM_FRAMES;
    refused(
        domain::configure(adversary, spare + 1, capacity),
        TASK_OVERCOMMIT,
        "an unbackable guarantee was accepted",
    )?;
    refused(
        domain::configure(adversary, 0, capacity + 1),
        TASK_OVERCOMMIT,
        "a limit above the root's was accepted",
    )?;
    refused(
        domain::configure(ROOT, 0, capacity),
        TASK_DENIED,
        "the root was configured",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the victim is guaranteed {VICTIM_FRAMES} frames; {spare} remain to guarantee."
    );

    // The adversary takes every frame that no guarantee reserves, then
    // reports on a mailbox that the victim's guarantee holds, so that the
    // supervisor tears it down only after its report.
    let report = expect(
        domain::create_mailbox(victim),
        "create the adversary's report mailbox",
    )?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "hog {report}").map_err(|_| "format the adversary's line")?;
    let hog = expect(
        domain::spawn(adversary, line.as_str()),
        "spawn the adversary",
    )?;
    expect(
        domain::grant_mailbox(report, hog, MAILBOX_SEND),
        "grant the adversary its report mailbox",
    )?;
    // The mailbox's frame is the one charged frame of the victim's guarantee.
    let full = capacity - VICTIM_FRAMES + 1;
    let mut used = memory(ROOT, "read the root's frames")?;
    for _ in 0..100_000 {
        if used.total == full {
            break;
        }
        domain::yield_now();
        used = memory(ROOT, "read the root's frames")?;
    }
    let taken = memory(adversary, "read the adversary's frames")?.total;
    let _ = writeln!(
        Console,
        "Domains: the adversary holds {taken} frames; only the victim's guarantee is free."
    );
    if used.total != full {
        return Err("the adversary did not take the unreserved frames");
    }
    // Above its own guarantee, the system domain gets nothing either, and
    // a second adversary task cannot start. Its address space returns.
    refused(
        domain::create_buffer(1),
        TASK_NO_MEMORY,
        "a buffer took a reserved frame",
    )?;
    refused(
        domain::spawn(adversary, "spin"),
        TASK_NO_MEMORY,
        "a task started in reserved frames",
    )?;
    if memory(ROOT, "read the root after the refusals")?.total != full {
        return Err("a refused request kept frames");
    }

    // The victim still allocates its whole guarantee.
    let task = expect(domain::spawn(victim, "victim"), "spawn the victim")?;
    if expect(domain::wait(task), "wait for the victim")? != TASK_EXITED {
        return Err("the victim did not get its guarantee");
    }
    if wait_value(report)? != HOG_REPORTED {
        return Err("the adversary reported wrongly");
    }
    let (tasks, _) = expect(domain::destroy(adversary), "destroy the adversary")?;
    if tasks != 1 || expect(domain::wait(hog), "collect the adversary")? != TASK_CANCELLED {
        return Err("the adversary was not torn down");
    }
    expect(
        domain::destroy_mailbox(report),
        "destroy the adversary's report mailbox",
    )?;
    expect(domain::destroy(victim), "destroy the victim")?;

    // Teardown returned both domains' guarantees and frames.
    let (whole, _) = expect(domain::create(ROOT), "create a tenant for the rest")?;
    let held = memory(ROOT, "read the root with one tenant")?.total;
    expect(
        domain::configure(whole, capacity - held, capacity),
        "guarantee everything but the system domain",
    )?;
    expect(domain::destroy(whole), "destroy that tenant")?;
    let _ = writeln!(Console, "Domains: teardown returned every guarantee.");
    Ok(())
}

/// The victim's guaranteed and limited subdomains.
const VICTIM_DOMAINS: u64 = 2;
/// The domains the pool may hold below itself.
const POOL_DOMAINS: u64 = 6;
/// The tasks the pool may hold. Task records are paged since ADR 0103, so
/// the pool's limit, not a fixed slot count, bounds the adversary.
const POOL_TASKS: u64 = 2;

/// One-page buffers the supervisor holds beside its first buffer, more than
/// the kernel's former table of two.
const MORE_BUFFERS: u64 = 6;

/// Create more buffers than the kernel's former fixed table held, each with
/// a record page charged beside its page (ADR 0101), and destroy them.
fn buffers(before: u64) -> Result<(), &'static str> {
    let mut addresses = [0; MORE_BUFFERS as usize];
    for address in &mut addresses {
        *address = expect(domain::create_buffer(1), "create another buffer")?;
    }
    let held = charged(Resource::Buffers, ROOT, "count the buffers")?;
    let frames = memory(ROOT, "read the root with the buffers")?.total;
    let _ = writeln!(
        Console,
        "Domains: the supervisor holds {held} buffers; their records raised the root to {frames} frames."
    );
    if held != MORE_BUFFERS + 1 || frames != before + 2 * MORE_BUFFERS {
        return Err("the buffers or their records are charged wrongly");
    }
    for address in addresses {
        expect(domain::destroy_buffer(address), "destroy another buffer")?;
    }
    if memory(ROOT, "read the root without the buffers")?.total != before {
        return Err("destroyed buffers kept frames");
    }
    Ok(())
}

fn charged(resource: Resource, slot: u64, what: &'static str) -> Result<u64, &'static str> {
    Ok(expect(domain::charged(resource, slot), what)?.total)
}

/// Inside a pool whose domain limit is far below the domain table,
/// guarantee a victim a task slot and domains, let an adversary take
/// every other task slot and every domain the pool allows, and check that
/// the victim still gets them, and that limits hold for grants (ADR 0097,
/// ADR 0099).
fn objects() -> Result<(), &'static str> {
    let tasks = expect(
        domain::quotas_of(Resource::Tasks, ROOT),
        "read the task quotas",
    )?;
    let domains = expect(
        domain::quotas_of(Resource::Domains, ROOT),
        "read the domain quotas",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the tree holds at most {} tasks and {} domains.",
        tasks.limit, domains.limit
    );
    if (tasks.guarantee, domains.guarantee) != (tasks.limit, domains.limit)
        || domains.limit + 2 > nova_abi::domains::MAX_DOMAINS as u64
        || (domains.limit + 2) * 5 != (tasks.limit + 3) * 4
        || charged(Resource::Tasks, ROOT, "count the tasks")? != 1
        || charged(Resource::Domains, ROOT, "count the domains")? != 0
    {
        return Err("the root's object quotas are not the tables");
    }
    let (pool, _) = expect(domain::create(ROOT), "create the pool")?;
    expect(
        domain::configure_resource(Resource::Tasks, pool, 1, POOL_TASKS),
        "guarantee the pool a task",
    )?;
    expect(
        domain::configure_resource(Resource::Domains, pool, VICTIM_DOMAINS, POOL_DOMAINS),
        "limit the pool's domains",
    )?;
    let (victim, _) = expect(domain::create(pool), "create the victim")?;
    let (adversary, _) = expect(domain::create(pool), "create the adversary")?;
    expect(
        domain::configure_resource(Resource::Tasks, victim, 1, 1),
        "guarantee the victim a task",
    )?;
    expect(
        domain::configure_resource(Resource::Domains, victim, VICTIM_DOMAINS, VICTIM_DOMAINS),
        "guarantee the victim domains",
    )?;
    expect(
        domain::configure_resource(Resource::Grants, victim, 0, 0),
        "deny the victim grants",
    )?;
    // The victim holds the pool's whole task guarantee.
    refused(
        domain::configure_resource(Resource::Tasks, adversary, 1, POOL_TASKS),
        TASK_OVERCOMMIT,
        "an unbackable task guarantee was accepted",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the victim is guaranteed 1 task and {VICTIM_DOMAINS} domains."
    );

    // The adversary creates subdomains until only the victim's guaranteed
    // domains fit in the pool, then fills every task slot the victim does
    // not hold.
    let breeder = expect(domain::spawn(adversary, "breeder"), "spawn the breeder")?;
    if expect(domain::wait(breeder), "wait for the breeder")? != TASK_EXITED {
        return Err("the breeder failed");
    }
    let bred = charged(
        Resource::Domains,
        adversary,
        "count the adversary's domains",
    )?;
    let held = charged(Resource::Domains, pool, "count the pool's domains")?;
    let _ = writeln!(
        Console,
        "Domains: the adversary holds {bred} subdomains; the pool holds {held} of {POOL_DOMAINS}."
    );
    if bred != POOL_DOMAINS - 2 - VICTIM_DOMAINS || held + VICTIM_DOMAINS != POOL_DOMAINS {
        return Err("the adversary did not take exactly the unreserved domains");
    }
    // The adversary spawns until only the victim's guaranteed task is
    // left in the pool.
    let mut spinners = [0; POOL_TASKS as usize];
    let mut spawned = 0;
    let status = loop {
        match domain::spawn(adversary, "spin") {
            Ok(id) if spawned < spinners.len() => {
                spinners[spawned] = id;
                spawned += 1;
            }
            Ok(_) => return Err("the adversary passed the pool's task limit"),
            Err(status) => break status,
        }
    };
    if status != TASK_BUSY || spawned as u64 != POOL_TASKS - 1 {
        return Err("the adversary took the victim's task slot");
    }
    let spinner = spinners[0];
    let held = charged(Resource::Tasks, ROOT, "count the tasks")?;
    if held != 1 + spawned as u64 {
        return Err("a refused task kept its slot");
    }
    // A buffer granted to the adversary is charged to it.
    let buffer = expect(domain::create_buffer(1), "create a buffer")?;
    expect(
        domain::grant_buffer(spinner, buffer),
        "grant the adversary the buffer",
    )?;
    if charged(Resource::Grants, adversary, "count the adversary's grants")? != 1
        || charged(Resource::Buffers, ROOT, "count the buffers")? != 1
    {
        return Err("the grant or the buffer is charged wrongly");
    }

    // The victim still gets its task and its domains, but no more.
    let claimant = expect(domain::spawn(victim, "claimant"), "spawn the claimant")?;
    if expect(domain::wait(claimant), "wait for the claimant")? != TASK_EXITED {
        return Err("the victim did not get its guarantee");
    }
    let holder = expect(domain::spawn(victim, "spin"), "spawn the victim again")?;
    refused(
        domain::grant_buffer(holder, buffer),
        TASK_OVER_LIMIT,
        "the victim passed its grant limit",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the victim holds its task and {VICTIM_DOMAINS} domains; its grant limit holds."
    );

    // Teardown cancels both tenants, revokes the grant and returns every
    // entry.
    let (cancelled, removed) = expect(domain::destroy(adversary), "destroy the adversary")?;
    if (cancelled, removed) != (spawned as u64, 3) {
        return Err("the adversary was not torn down");
    }
    for &id in &spinners[..spawned] {
        if expect(domain::wait(id), "collect the adversary")? != TASK_CANCELLED {
            return Err("the adversary was not torn down");
        }
    }
    let (cancelled, removed) = expect(domain::destroy(victim), "destroy the victim")?;
    if (cancelled, removed) != (1, 3)
        || expect(domain::wait(holder), "collect the victim")? != TASK_CANCELLED
    {
        return Err("the victim was not torn down");
    }
    if expect(domain::destroy(pool), "destroy the pool")? != (0, 1) {
        return Err("the pool was not torn down");
    }
    expect(domain::destroy_buffer(buffer), "destroy the buffer")?;
    for (resource, start) in [
        (Resource::Tasks, 1),
        (Resource::Domains, 0),
        (Resource::Buffers, 0),
        (Resource::Grants, 0),
    ] {
        if charged(resource, ROOT, "count the root's objects")? != start {
            return Err("objects remain charged after teardown");
        }
    }
    let _ = writeln!(
        Console,
        "Domains: teardown returned every task slot, domain entry and grant."
    );
    Ok(())
}

/// Fill the tree with domains below one tenant until their record pages
/// take every free frame, then tear them down at once (ADR 0099). The
/// supervisor keeps a capability for each in its table (ADR 0100).
fn scale(start: Memory) -> Result<(), &'static str> {
    let capacity = quotas(ROOT, "read the root's quotas")?.limit;
    let (tenant, _) = expect(domain::create(ROOT), "create the scale tenant")?;
    let mut created = 0;
    let mut last = tenant;
    let status = loop {
        match domain::create(tenant) {
            Ok((slot, _)) => {
                created += 1;
                last = slot;
            }
            Err(status) => break status,
        }
    };
    let held = usage(tenant, "query the scale tenant")?;
    let records = memory(tenant, "read the scale tenant's frames")?;
    let full = memory(ROOT, "read the full root")?.total;
    let _ = writeln!(
        Console,
        "Domains: one tenant holds {} domains in {} record frames; the tree holds {full} of {capacity} frames.",
        held.domains, records.total
    );
    let _ = writeln!(
        Console,
        "Domains: the supervisor holds {} capabilities, the last in slot {last}.",
        last + 1
    );
    if status != TASK_NO_MEMORY
        || held.domains != created + 1
        || records.own != created
        || records.total != created
        || full != capacity
        || created != capacity - start.total - 1
        || last != tenant + created
    {
        return Err("the record pages did not fill exactly the free frames");
    }
    // A released slot holds nothing to release again, and the domain stays.
    expect(domain::release(last), "release a capability")?;
    refused(
        domain::release(last),
        TASK_NOT_FOUND,
        "an empty capability slot was released",
    )?;
    let (tasks, domains) = expect(domain::destroy(tenant), "destroy the scale tenant")?;
    if (tasks, domains) != (0, created + 1)
        || memory(ROOT, "read the root after the scale tenant")?.total != start.total
    {
        return Err("the scale tenant's records were not returned");
    }
    let _ = writeln!(
        Console,
        "Domains: teardown returned {} domains and their record frames.",
        created + 1
    );
    Ok(())
}

/// Build a chain of domains to the depth limit, keeping only the top and
/// bottom capabilities, and check that the chain cannot grow deeper
/// (ADR 0099).
fn depth() -> Result<(), &'static str> {
    let depth = u64::from(nova_abi::domains::MAX_DEPTH);
    let (top, _) = expect(domain::create(ROOT), "create the chain's top")?;
    let mut bottom = top;
    for _ in 1..depth {
        let (next, _) = expect(domain::create(bottom), "deepen the chain")?;
        if bottom != top {
            expect(domain::release(bottom), "release a chain capability")?;
        }
        bottom = next;
    }
    refused(
        domain::create(bottom),
        TASK_BUSY,
        "the chain passed the depth limit",
    )?;
    let _ = writeln!(
        Console,
        "Domains: a chain of {depth} domains below the root cannot grow deeper."
    );
    if usage(top, "query the chain")?.domains != depth {
        return Err("the chain holds the wrong domains");
    }
    expect(domain::release(bottom), "release the chain's bottom")?;
    if expect(domain::destroy(top), "destroy the chain")? != (0, depth) {
        return Err("the chain was not torn down");
    }
    Ok(())
}

/// The most children the crowd phase keeps; the frame budget stops it
/// first.
const CROWD: usize = 8;

/// Run more children at once than the kernel's former two child slots,
/// each in a paged task record charged to its tenant, until the record
/// and address space of the next one no longer fit in memory; then tear
/// them down at once (ADR 0103).
fn crowd() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the crowd tenant")?;
    let mut children = [0; CROWD];
    let mut spawned = 0;
    let status = loop {
        match domain::spawn(tenant, "spin") {
            Ok(id) if spawned < CROWD => {
                children[spawned] = id;
                spawned += 1;
            }
            Ok(_) => return Err("the crowd outgrew its budget"),
            Err(status) => break status,
        }
    };
    if status != TASK_NO_MEMORY || spawned <= 2 {
        return Err("the crowd stopped for the wrong reason");
    }
    let held = memory(tenant, "read the crowd's frames")?.total;
    let each = held / spawned as u64;
    let _ = writeln!(
        Console,
        "Domains: the supervisor runs {spawned} children at once; each holds {each} frames with its record."
    );
    if held != each * spawned as u64 || usage(tenant, "query the crowd")?.tasks != spawned as u64 {
        return Err("the crowd is charged wrongly");
    }
    let (cancelled, removed) = expect(domain::destroy(tenant), "destroy the crowd")?;
    if (cancelled, removed) != (spawned as u64, 1) {
        return Err("the crowd was not torn down");
    }
    for &id in &children[..spawned] {
        if expect(domain::wait(id), "collect a crowd child")? != TASK_CANCELLED {
            return Err("a crowd child was not cancelled");
        }
    }
    let _ = writeln!(
        Console,
        "Domains: teardown cancelled {spawned} children and returned their records."
    );
    Ok(())
}

/// The mailboxes the mail tenant may hold.
const TENANT_MAILBOXES: u64 = 2;
/// The request the supervisor sends through the tenant's mailboxes.
const REQUEST: u64 = 41;

/// Bounded text for a child's argument line.
struct Line {
    bytes: [u8; 64],
    length: usize,
}

impl Line {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.length + text.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

/// Create two mailboxes in a tenant limited to two, grant a tenant task
/// the receive side of one and the send side of the other, carry a request
/// and its reply through them, and check that destroying the tenant
/// removes both mailboxes and their grants (ADR 0104).
fn mail() -> Result<(), &'static str> {
    let (tenant, _) = expect(domain::create(ROOT), "create the mail tenant")?;
    expect(
        domain::configure_resource(Resource::Mailboxes, tenant, 0, TENANT_MAILBOXES),
        "limit the tenant's mailboxes",
    )?;
    let request = expect(domain::create_mailbox(tenant), "create the request mailbox")?;
    let reply = expect(domain::create_mailbox(tenant), "create the reply mailbox")?;
    refused(
        domain::create_mailbox(tenant),
        TASK_OVER_LIMIT,
        "the tenant passed its mailbox limit",
    )?;
    if charged(Resource::Mailboxes, tenant, "count the tenant's mailboxes")? != TENANT_MAILBOXES
        || memory(tenant, "read the tenant's frames")?.total != TENANT_MAILBOXES
    {
        return Err("the mailboxes are charged wrongly");
    }
    // Fill the request mailbox before the echo task exists, so that no
    // receive can empty it between the two sends.
    expect(domain::send(request, REQUEST), "send the request")?;
    refused(
        domain::send(request, REQUEST),
        TASK_BUSY,
        "a full mailbox took a second value",
    )?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "echo {request} {reply}").map_err(|_| "format the echo line")?;
    let echo = expect(domain::spawn(tenant, line.as_str()), "spawn the echo task")?;
    // The request is already queued. Allow the child to send its reply
    // before granting the receive that can let it consume the request.
    expect(
        domain::grant_mailbox(reply, echo, MAILBOX_SEND),
        "grant the reply mailbox",
    )?;
    expect(
        domain::grant_mailbox(request, echo, MAILBOX_RECEIVE),
        "grant the request mailbox",
    )?;
    refused(
        domain::grant_mailbox(reply, echo, MAILBOX_RECEIVE),
        TASK_BUSY,
        "a second grant was accepted",
    )?;
    if charged(Resource::Grants, tenant, "count the tenant's grants")? != 2 {
        return Err("the mailbox grants are charged wrongly");
    }
    let answer = wait_value(reply)?;
    let _ = writeln!(
        Console,
        "Domains: a tenant's mailboxes carried {REQUEST} and {answer}; it holds {TENANT_MAILBOXES} mailboxes and 2 grants."
    );
    if answer != REQUEST + 1 {
        return Err("the echo task answered wrongly");
    }
    let (cancelled, removed) = expect(domain::destroy(tenant), "destroy the mail tenant")?;
    if (cancelled, removed) != (1, 1)
        || expect(domain::wait(echo), "collect the echo task")? != TASK_CANCELLED
    {
        return Err("the mail tenant was not torn down");
    }
    for handle in [request, reply] {
        refused(
            domain::send(handle, REQUEST),
            TASK_NOT_FOUND,
            "a destroyed mailbox took a value",
        )?;
    }
    let _ = writeln!(
        Console,
        "Domains: teardown destroyed both mailboxes; their handles are unknown."
    );
    Ok(())
}

/// The tenants of the scale scenario (ADR 0105).
const TENANTS: usize = 64;
/// Each scale tenant's frame guarantee and limit.
const SCALE_FRAMES: (u64, u64) = (16, 32);
/// Each scale tenant's guaranteed and limited mailboxes; it holds two and
/// keeps the third free.
const SCALE_MAILBOXES: u64 = 3;
/// The request base of the scale scenario; tenant `i` gets `BASE + i`.
const BASE: u64 = 1000;

#[cfg(feature = "fixed-work")]
#[path = "domains/fixed_work.rs"]
mod fixed_work;
#[cfg(feature = "task-scale")]
#[path = "domains/task_scale.rs"]
mod task_scale;

/// Run 64 tenants, each with a guaranteed task, frames and mailboxes, an
/// echo task and two mailboxes; carry a request to every tenant and back;
/// let an adversary take every mailbox entry no guarantee reserves; check
/// that every tenant still gets its guaranteed mailbox; then tear all of
/// them down (ADR 0105).
fn tenants() -> Result<(), &'static str> {
    let start = memory(ROOT, "read the root's frames")?;
    let frames = quotas(ROOT, "read the root's frame quotas")?.limit;
    let capacity = |resource| {
        expect(domain::quotas_of(resource, ROOT), "read the root's quotas").map(|q| q.limit)
    };
    let (tasks, mailboxes) = (capacity(Resource::Tasks)?, capacity(Resource::Mailboxes)?);
    let _ = writeln!(
        Console,
        "Tenants: the tree holds {frames} frames, {tasks} tasks and {mailboxes} mailboxes."
    );
    let mut slots = [0; TENANTS];
    let mut ids = [0; TENANTS];
    let mut requests = [0; TENANTS];
    let mut replies = [0; TENANTS];
    for tenant in 0..TENANTS {
        let (slot, _) = expect(domain::create(ROOT), "create a tenant")?;
        expect(
            domain::configure_resource(Resource::Frames, slot, SCALE_FRAMES.0, SCALE_FRAMES.1),
            "guarantee a tenant frames",
        )?;
        expect(
            domain::configure_resource(Resource::Tasks, slot, 1, 1),
            "guarantee a tenant a task",
        )?;
        expect(
            domain::configure_resource(Resource::Mailboxes, slot, SCALE_MAILBOXES, SCALE_MAILBOXES),
            "guarantee a tenant mailboxes",
        )?;
        let request = expect(domain::create_mailbox(slot), "create a request mailbox")?;
        let reply = expect(domain::create_mailbox(slot), "create a reply mailbox")?;
        let mut line = Line {
            bytes: [0; 64],
            length: 0,
        };
        write!(line, "echo {request} {reply}").map_err(|_| "format the echo line")?;
        let id = expect(domain::spawn(slot, line.as_str()), "spawn a tenant task")?;
        expect(
            domain::grant_mailbox(request, id, MAILBOX_RECEIVE),
            "grant a request mailbox",
        )?;
        expect(
            domain::grant_mailbox(reply, id, MAILBOX_SEND),
            "grant a reply mailbox",
        )?;
        (slots[tenant], ids[tenant]) = (slot, id);
        (requests[tenant], replies[tenant]) = (request, reply);
    }
    let _ = writeln!(
        Console,
        "Tenants: {TENANTS} tenants each run a task with 2 mailboxes."
    );
    for (tenant, &request) in requests.iter().enumerate() {
        expect(
            domain::send(request, BASE + tenant as u64),
            "send a tenant its request",
        )?;
    }
    for (tenant, &reply) in replies.iter().enumerate() {
        if wait_value(reply)? != BASE + tenant as u64 + 1 {
            return Err("a tenant answered wrongly");
        }
    }
    let _ = writeln!(Console, "Tenants: every tenant answered its request.");

    // Every tenant is charged the same: its task's address space, table and
    // record and its two mailbox records; the root also pays each tenant's
    // domain record.
    let each = memory(slots[0], "read a tenant's frames")?.total;
    for &slot in &slots {
        if memory(slot, "read a tenant's frames")?.total != each
            || charged(Resource::Tasks, slot, "count a tenant's tasks")? != 1
            || charged(Resource::Mailboxes, slot, "count a tenant's mailboxes")? != 2
            || charged(Resource::Grants, slot, "count a tenant's grants")? != 2
        {
            return Err("a tenant is charged wrongly");
        }
    }
    let held = memory(ROOT, "read the root's frames with the tenants")?.total;
    let _ = writeln!(
        Console,
        "Tenants: each tenant holds {each} frames, 1 task, 2 mailboxes and 2 grants; the root holds {held} frames."
    );
    if held != start.total + TENANTS as u64 * (each + 1) {
        return Err("the root's frames do not add up");
    }

    // The adversary takes every mailbox entry that no guarantee reserves.
    let (adversary, _) = expect(domain::create(ROOT), "create the adversary")?;
    let hoarder = expect(domain::spawn(adversary, "hoarder"), "spawn the hoarder")?;
    let free = mailboxes - TENANTS as u64 * SCALE_MAILBOXES;
    let mut taken = 0;
    for _ in 0..100_000 {
        taken = charged(
            Resource::Mailboxes,
            adversary,
            "count the adversary's mailboxes",
        )?;
        if taken >= free {
            break;
        }
        domain::yield_now();
    }
    // The hoarder reports its count after its last mailbox, which the
    // supervisor, entitled to the system domain's CPU guarantee, may see
    // first (ADR 0123). It creates a subdomain once it reported.
    for _ in 0..100_000 {
        if usage(adversary, "query the adversary")?.domains == 2 {
            break;
        }
        domain::yield_now();
    }
    let adversary_usage = usage(adversary, "query the adversary")?;
    if taken != free || adversary_usage.tasks != 1 || adversary_usage.domains != 2 {
        return Err("the adversary did not take exactly the free mailboxes");
    }
    refused(
        domain::create_mailbox(adversary),
        TASK_BUSY,
        "the adversary passed the free mailboxes",
    )?;
    for &slot in &slots {
        expect(
            domain::create_mailbox(slot),
            "a tenant did not get its guaranteed mailbox",
        )?;
    }
    let _ = writeln!(
        Console,
        "Tenants: the adversary holds {taken} mailboxes; every tenant still created its guaranteed third."
    );

    // Teardown cancels every task and returns every frame.
    if expect(domain::destroy(adversary), "destroy the adversary")? != (1, 2)
        || expect(domain::wait(hoarder), "collect the hoarder")? != TASK_CANCELLED
    {
        return Err("the adversary was not torn down");
    }
    for (&slot, &id) in slots.iter().zip(&ids) {
        if expect(domain::destroy(slot), "destroy a tenant")? != (1, 1)
            || expect(domain::wait(id), "collect a tenant task")? != TASK_CANCELLED
        {
            return Err("a tenant was not torn down");
        }
    }
    let end = memory(ROOT, "read the root's frames after teardown")?;
    for (resource, start) in [
        (Resource::Tasks, 1),
        (Resource::Domains, 0),
        (Resource::Mailboxes, 0),
        (Resource::Grants, 0),
    ] {
        if charged(resource, ROOT, "count the root's objects")? != start {
            return Err("objects remain charged after teardown");
        }
    }
    let _ = writeln!(
        Console,
        "Tenants: teardown cancelled {} tasks and returned {} frames; the root holds {} again.",
        TENANTS + 1,
        held - end.total,
        end.total
    );
    if end != start {
        return Err("frames remain charged after teardown");
    }
    heap_quota(start)
}

/// The frame limit of the heap quota phase's tenant.
const GROWER_FRAMES: u64 = 1024;

/// A tenant's heap is bounded only by its domain's frame limit, not by a
/// per-task constant: its task grows the heap a page at a time until the
/// limit refuses, and teardown returns every page and table (ADR 0106).
fn heap_quota(start: Memory) -> Result<(), &'static str> {
    let (slot, _) = expect(domain::create(ROOT), "create the grower")?;
    expect(
        domain::configure_resource(Resource::Frames, slot, GROWER_FRAMES, GROWER_FRAMES),
        "limit the grower's frames",
    )?;
    let id = expect(domain::spawn(slot, "grower"), "spawn the grower")?;
    // A page that needs a new leaf takes two frames, so the last frame
    // may stay unused.
    let mut total = 0;
    for _ in 0..100_000 {
        total = memory(slot, "read the grower's frames")?.total;
        if total + 1 >= GROWER_FRAMES {
            break;
        }
        domain::yield_now();
    }
    if total + 1 < GROWER_FRAMES || total > GROWER_FRAMES {
        return Err("the grower's heap did not reach its domain's limit");
    }
    // The grower may still take its last frame, then checks and reports
    // its heap, which may all happen on an AP. Then it trades a heap page
    // for a subdomain: growth never changes its domain count.
    for _ in 0..100_000 {
        if usage(slot, "query the grower")?.domains == 2 {
            break;
        }
        domain::yield_now();
    }
    total = memory(slot, "read the grower's frames")?.total;
    if usage(slot, "query the grower")?.domains != 2 || total + 1 < GROWER_FRAMES {
        return Err("the grower did not finish its report");
    }
    let held = memory(ROOT, "read the root's frames with the grower")?.total;
    // The grower's task, its domain and its signal domain.
    if expect(domain::destroy(slot), "destroy the grower")? != (1, 2)
        || expect(domain::wait(id), "collect the grower")? != TASK_CANCELLED
    {
        return Err("the grower was not torn down");
    }
    let end = memory(ROOT, "read the root's frames after the grower")?;
    let _ = writeln!(
        Console,
        "Tenants: the grower's teardown returned {} frames; the root holds {} again.",
        held - end.total,
        end.total
    );
    if end != start {
        return Err("frames remain charged after the grower");
    }
    Ok(())
}

/// Grow the heap a page at a time until the own domain's frame limit
/// refuses, check that the heap holds exactly the rest of the limit, then
/// hold it until cancelled.
fn grower() -> Result<(), &'static str> {
    let before = memory(OWN, "read the grower's own frames")?.total;
    let mut pages: u64 = 0;
    let status = loop {
        match domain::grow_heap(1) {
            Ok(_) => pages += 1,
            Err(status) => break status,
        }
    };
    let own = memory(OWN, "read the grower's own frames")?.total;
    let limit = quotas(OWN, "read the grower's quotas")?.limit;
    // One directory and a leaf for every 512 pages map the heap.
    let tables = 1 + pages.div_ceil(512);
    let _ = writeln!(
        Console,
        "Tenants: the grower's heap reached {pages} pages and {tables} tables in {own} of {limit} frames."
    );
    if status != TASK_OVER_LIMIT || own != before + pages + tables || own + 1 < limit {
        return Err("the grower's heap did not stop at its domain's limit");
    }
    // Tell the supervisor that the check and the report are done: return a
    // page and use its frame for a subdomain, which it waits for.
    expect(domain::shrink_heap(1), "return the grower's last page")?;
    expect(domain::create(OWN), "create the grower's signal domain")?;
    spin()
}

/// Create mailboxes in the own domain until the kernel refuses, then hold
/// them until cancelled.
/// Mailboxes the hoarder creates and destroys before it hoards: each
/// destroy unmaps a record page from the CPU that runs the hoarder, and the
/// next create maps a page again (ADR 0119).
const CHURNED_MAILBOXES: u64 = 64;

fn hoarder() -> Result<(), &'static str> {
    let mut last = None;
    for _ in 0..CHURNED_MAILBOXES {
        let handle = expect(domain::create_mailbox(OWN), "create a churned mailbox")?;
        if last.is_some_and(|last| handle <= last) {
            return Err("a churned mailbox reused a handle");
        }
        // The fresh record holds no value.
        refused(
            domain::receive(handle),
            TASK_EMPTY,
            "a churned mailbox held a value",
        )?;
        expect(domain::destroy_mailbox(handle), "destroy a churned mailbox")?;
        last = Some(handle);
    }
    let mut created = 0;
    let status = loop {
        match domain::create_mailbox(OWN) {
            Ok(_) => created += 1,
            Err(status) => break status,
        }
    };
    // Buffer calls restart on the BSP. Keep this check after the AP
    // mailbox workload so the denial cannot move its first unmaps.
    refused(
        domain::create_buffer(1),
        TASK_DENIED,
        "nonleader buffer create",
    )?;
    let _ = writeln!(
        Console,
        "Tenants: the adversary created and destroyed {CHURNED_MAILBOXES} mailboxes, then created {created} before the kernel refused."
    );
    if status != TASK_BUSY {
        return Err("the hoarder stopped for the wrong reason");
    }
    // A subdomain tells the supervisor that the report is out: its
    // mailbox count stops changing before the report.
    expect(domain::create(OWN), "create the hoarder's signal domain")?;
    spin()
}

/// The mailboxes the guarantee phase's pool may hold.
const POOL_MAILBOXES: u64 = 3;

/// Inside a pool limited to three mailboxes, guarantee a victim one and
/// let an adversary create mailboxes until the pool refuses; the victim
/// must still get its mailbox (ADR 0097, ADR 0104).
fn mail_guarantee() -> Result<(), &'static str> {
    let (pool, _) = expect(domain::create(ROOT), "create the mailbox pool")?;
    expect(
        domain::configure_resource(Resource::Mailboxes, pool, 1, POOL_MAILBOXES),
        "limit the pool's mailboxes",
    )?;
    let (victim, _) = expect(domain::create(pool), "create the mailbox victim")?;
    let (adversary, _) = expect(domain::create(pool), "create the mailbox adversary")?;
    expect(
        domain::configure_resource(Resource::Mailboxes, victim, 1, 1),
        "guarantee the victim a mailbox",
    )?;
    let mut created = 0;
    let status = loop {
        match domain::create_mailbox(adversary) {
            Ok(_) if created < POOL_MAILBOXES => created += 1,
            Ok(_) => return Err("the adversary passed the pool's mailbox limit"),
            Err(status) => break status,
        }
    };
    if status != TASK_BUSY || created != POOL_MAILBOXES - 1 {
        return Err("the adversary took the victim's mailbox");
    }
    expect(
        domain::create_mailbox(victim),
        "the victim did not get its guaranteed mailbox",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the adversary created {created} mailboxes; the victim still got its guaranteed one."
    );
    if expect(domain::destroy(pool), "destroy the mailbox pool")? != (0, 3)
        || charged(Resource::Mailboxes, ROOT, "count the root's mailboxes")? != 0
    {
        return Err("the mailbox pool was not torn down");
    }
    Ok(())
}

/// Receive from mailbox `handle`, waiting while it is empty (ADR 0114).
fn wait_value(handle: u64) -> Result<u64, &'static str> {
    match domain::wait_receive(handle) {
        Ok(value) => Ok(value),
        // Every task waited, so none could send it.
        Err(TASK_EMPTY) => Err("no value can arrive"),
        Err(_) => Err("receive from a mailbox"),
    }
}

/// Answer one request on the mailbox `request` with its successor on the
/// mailbox `reply`, check that the receive grant carries no send right,
/// then wait to be cancelled: on the request mailbox while it exists, which
/// takes no CPU time (ADR 0114).
fn echo(request: &str, reply: &str) -> Result<(), &'static str> {
    let request = request.parse().map_err(|_| "parse the request handle")?;
    let reply = reply.parse().map_err(|_| "parse the reply handle")?;
    // The supervisor grants the mailboxes after the spawn, so a receive may
    // be denied until then.
    let mut value = None;
    for _ in 0..100_000 {
        match domain::wait_receive(request) {
            Ok(received) => {
                value = Some(received);
                break;
            }
            Err(TASK_EMPTY | TASK_DENIED) => domain::yield_now(),
            Err(_) => return Err("receive the request"),
        }
    }
    let value: u64 = value.ok_or("no request arrived")?;
    refused(
        domain::send(request, value),
        TASK_DENIED,
        "a receive grant allowed a send",
    )?;
    expect(domain::send(reply, value + 1), "send the reply")?;
    while domain::wait_receive(request) != Err(TASK_NOT_FOUND) {}
    spin()
}

/// Create subdomains of the own domain until its pool refuses.
fn breeder() -> Result<(), &'static str> {
    let mut created = 0;
    let status = loop {
        match domain::create(OWN) {
            Ok(_) => created += 1,
            Err(status) => break status,
        }
    };
    let _ = writeln!(
        Console,
        "Domains: the adversary created {created} subdomains before the pool refused."
    );
    // It still holds a free capability slot, so the pool refused it.
    if status != TASK_BUSY || created >= nova_abi::domains::SLOTS as u64 - 1 {
        return Err("the adversary stopped for the wrong reason");
    }
    Ok(())
}

/// Create the own domain's guaranteed subdomains, then meet its limit.
fn claimant() -> Result<(), &'static str> {
    let own = expect(
        domain::quotas_of(Resource::Domains, OWN),
        "read the own domain quotas",
    )?;
    for _ in 0..own.guarantee {
        expect(domain::create(OWN), "create a guaranteed subdomain")?;
    }
    refused(
        domain::create(OWN),
        TASK_OVER_LIMIT,
        "the victim passed its domain limit",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the victim created its {} guaranteed subdomains, then met its limit.",
        own.guarantee
    );
    Ok(())
}

/// Grow the heap a page at a time until memory runs out, then hold it.
/// The value an adversary sends once it has reported.
const HOG_REPORTED: u64 = 1;

/// Grow the heap until memory runs out, report, tell the supervisor on
/// mailbox `report` once its grant arrives, then spin.
fn hog(report: &str) -> Result<(), &'static str> {
    let report = report.parse().map_err(|_| "parse the report handle")?;
    let mut pages = 0;
    let status = loop {
        match domain::grow_heap(1) {
            Ok(_) => pages += 1,
            Err(status) => break status,
        }
    };
    let _ = writeln!(
        Console,
        "Domains: the adversary grew {pages} heap pages before memory ran out."
    );
    if status != TASK_NO_MEMORY {
        return Err("the adversary stopped for the wrong reason");
    }
    loop {
        match domain::send(report, HOG_REPORTED) {
            Ok(()) => break,
            // The supervisor grants the mailbox after the spawn.
            Err(TASK_DENIED) => domain::yield_now(),
            Err(_) => return Err("send the adversary's report"),
        }
    }
    spin()
}

/// Allocate the whole guarantee of the own domain, then meet its limit.
fn victim() -> Result<(), &'static str> {
    let own = quotas(OWN, "read the own quotas")?;
    // The first page also takes the heap's directory and leaf.
    let mut total = memory(OWN, "read the own frames")?.total;
    while total < own.guarantee {
        expect(domain::grow_heap(1), "grow within the guarantee")?;
        total = memory(OWN, "read the own frames")?.total;
    }
    refused(
        domain::grow_heap(1),
        TASK_OVER_LIMIT,
        "the victim passed its limit",
    )?;
    let _ = writeln!(
        Console,
        "Domains: the victim allocated its guarantee of {total} frames, then met its limit."
    );
    if total != own.guarantee || own.limit != own.guarantee {
        return Err("the victim's frames do not match its guarantee");
    }
    Ok(())
}

/// Grow the heap, which charges the tenant's domain, then spin.
fn heap() -> Result<(), &'static str> {
    expect(domain::grow_heap(HEAP_PAGES), "grow the heap")?;
    spin()
}

/// Probe what a tenant's member capability allows.
fn tenant() -> Result<(), &'static str> {
    let own = usage(OWN, "query the own domain")?;
    if (own.domains, own.tasks, own.rights) != (1, 1, rights::MEMBER) {
        return Err("the tenant's own domain looks wrong");
    }
    // A member may read its domain's frames, all of them its own task's.
    let frames = memory(OWN, "read the own domain's frames")?;
    if frames.total == 0 || frames.own != frames.total {
        return Err("the tenant's frames look wrong");
    }
    refused(
        domain::destroy(OWN),
        TASK_DENIED,
        "a tenant destroyed its own domain",
    )?;
    for slot in 1..4 {
        refused(
            domain::query(slot),
            TASK_NOT_FOUND,
            "a tenant reached another slot",
        )?;
    }
    refused(
        domain::spawn(OWN, "spin"),
        TASK_DENIED,
        "a tenant task spawned",
    )?;
    // A tenant may divide its own domain and destroy what it created.
    let (child, _) = expect(domain::create(OWN), "create a tenant subdomain")?;
    if usage(OWN, "query after the subdomain")?.domains != 2 {
        return Err("the subdomain is not below the tenant");
    }
    // It may limit that subdomain, but not guarantee it frames that its
    // own domain is not guaranteed, nor configure its own domain.
    expect(domain::configure(child, 0, 1), "limit the tenant subdomain")?;
    refused(
        domain::configure(child, 1, 1),
        TASK_OVERCOMMIT,
        "a tenant guaranteed what it does not have",
    )?;
    refused(
        domain::configure(OWN, 0, 1),
        TASK_DENIED,
        "a tenant configured its own domain",
    )?;
    expect(domain::destroy(child), "destroy the tenant subdomain")?;
    // Its capability table holds more than the four slots it once had.
    let mut created = [0; 5];
    for slot in &mut created {
        (*slot, _) = expect(domain::create(OWN), "create a filler subdomain")?;
    }
    if created[4] != 5 {
        return Err("the filler capabilities are not in consecutive slots");
    }
    for &slot in &created {
        expect(domain::destroy(slot), "destroy a filler subdomain")?;
    }
    if usage(OWN, "query after the fillers")?.domains != 1 {
        return Err("the filler subdomains remain");
    }
    let _ = writeln!(Console, "Domains: tenant B is confined to its domain.");
    Ok(())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}

/// The volume owners of the namespace scenario's tenants (ADR 0128).
const OWNER_A: u64 = 101;
const OWNER_B: u64 = 102;
/// An owner that no namespace uses.
const OWNER_C: u64 = 103;

/// Bind tenants A, its subdomain A1, and B to their own directories, and
/// leave C without one. Each binding that would reach above a namespace,
/// reuse an owner or take another owner's directory is refused.
fn namespaces() -> Result<(), &'static str> {
    let (a, _) = expect(domain::create(ROOT), "create tenant A")?;
    let (b, _) = expect(domain::create(ROOT), "create tenant B")?;
    let (c, _) = expect(domain::create(ROOT), "create tenant C")?;
    let (a1, _) = expect(domain::create(a), "create A1")?;
    let refusals = [
        (ROOT, "/data/root", OWNER_A, "the root was bound"),
        (a, "/data/tenants/a", 0, "a tenant took the system's owner"),
        (
            a,
            "/data/system/a",
            OWNER_A,
            "a tenant was bound in the package store",
        ),
        (
            a,
            "/data",
            OWNER_A,
            "a tenant was bound to the whole volume",
        ),
        (a, "/boot", OWNER_A, "a tenant was bound outside the volume"),
    ];
    for (slot, path, owner, what) in refusals {
        refused(domain::namespace(slot, path, owner), TASK_DENIED, what)?;
    }
    // Only the resource manager starts packages in tenants and polls the
    // console (ADR 0131).
    refused(
        domain::spawn_package(a, "workload", ""),
        TASK_DENIED,
        "the supervisor started a package",
    )?;
    refused(
        domain::poll_console(),
        TASK_DENIED,
        "the supervisor polled the console",
    )?;
    let root_a = expect(domain::namespace(a, "/data/tenants/a", OWNER_A), "bind A")?;
    refused(
        domain::namespace(a, "/data/tenants/other", OWNER_A),
        TASK_BUSY,
        "a tenant was bound twice",
    )?;
    refused(
        domain::namespace(b, "/data/tenants/b", OWNER_A),
        TASK_DENIED,
        "B took A's owner",
    )?;
    refused(
        domain::namespace(b, "/data/tenants/a", OWNER_B),
        TASK_DENIED,
        "B took A's directory",
    )?;
    let root_b = expect(domain::namespace(b, "/data/tenants/b", OWNER_B), "bind B")?;
    // A1's path is in A's namespace, and it keeps A's owner.
    for (owner, what) in [
        (OWNER_B, "A1 took B's owner"),
        (OWNER_C, "A1 took a new owner"),
    ] {
        refused(
            domain::namespace(a1, "/data/inner", owner),
            TASK_DENIED,
            what,
        )?;
    }
    let root_a1 = expect(domain::namespace(a1, "/data/inner", OWNER_A), "bind A1")?;
    for (slot, role) in [(a, "alpha"), (b, "beta"), (a1, "inner"), (c, "outsider")] {
        let task = expect(domain::spawn(slot, role), "spawn a namespace task")?;
        if expect(domain::wait(task), "wait for a namespace task")? != TASK_EXITED {
            return Err("a namespace task failed");
        }
    }
    // One task of A1 keeps a file open while another tries to remove it.
    let holder = expect(domain::spawn(a1, "holder"), "spawn the holder")?;
    let remover = expect(domain::spawn(a1, "remover"), "spawn the remover")?;
    for task in [remover, holder] {
        if expect(domain::wait(task), "wait for an open-file task")? != TASK_EXITED {
            return Err("an open-file task failed");
        }
    }
    writeln!(
        Console,
        "Namespaces: A at {root_a}, A1 at {root_a1}, B at {root_b}; 10 bindings refused."
    )
    .map_err(|_| "console")
}

fn vfs_expect<T>(result: Result<T, vfs::Error>, what: &'static str) -> Result<T, &'static str> {
    result.map_err(|_| what)
}

fn vfs_refused<T>(
    result: Result<T, vfs::Error>,
    error: vfs::Error,
    what: &'static str,
) -> Result<(), &'static str> {
    match result {
        Err(actual) if actual == error => Ok(()),
        _ => Err(what),
    }
}

/// Write `text` to the new file at `path`.
fn put(path: &str, text: &str) -> Result<(), &'static str> {
    vfs_expect(vfs::create_file(path), "create a file")?;
    let mut file = vfs_expect(Handle::open(path, vfs::WRITE), "open a file to write")?;
    if vfs_expect(file.write(text.as_bytes()), "write a file")? != text.len() {
        return Err("a short write");
    }
    Ok(())
}

/// Whether the file at `path` holds exactly `text`.
fn holds(path: &str, text: &str) -> Result<bool, &'static str> {
    let mut file = vfs_expect(Handle::open(path, vfs::READ), "open a file to read")?;
    let mut bytes = [0; 64];
    let count = vfs_expect(file.read(&mut bytes), "read a file")?;
    Ok(&bytes[..count] == text.as_bytes())
}

/// The names in directory `path`, joined by spaces, and their count.
fn names(path: &str, out: &mut [u8; 128]) -> Result<(usize, usize), &'static str> {
    let mut directory = vfs_expect(Handle::open(path, vfs::TRAVERSE), "open a directory")?;
    let (mut length, mut count) = (0, 0);
    let mut name = [0; vfs::MAX_NAME];
    while let Some(next) = vfs_expect(directory.next(&mut name), "list a directory")? {
        let end = length + usize::from(count > 0) + next.len();
        if end > out.len() {
            return Err("a long listing");
        }
        if count > 0 {
            out[length] = b' ';
            length += 1;
        }
        out[length..end].copy_from_slice(next.as_bytes());
        length = end;
        count += 1;
    }
    Ok((length, count))
}

/// Paths outside a namespace that its tasks must not reach.
fn escapes() -> Result<usize, &'static str> {
    let hidden = [
        "/data/tenants",
        "/data/tenants/b",
        "/data/system",
        "/data/a",
    ];
    for path in hidden {
        vfs_refused(
            Handle::open(path, vfs::TRAVERSE),
            vfs::Error::NotFound,
            "a task reached above its namespace",
        )?;
    }
    vfs_refused(
        Handle::open("/data/../tenants", vfs::TRAVERSE),
        vfs::Error::InvalidPath,
        "a task walked above its namespace",
    )?;
    vfs_refused(
        vfs::remove("/data"),
        vfs::Error::Denied,
        "a task removed its namespace",
    )?;
    vfs_refused(
        vfs::rename("/data", "/data/moved"),
        vfs::Error::Denied,
        "a task moved its namespace",
    )?;
    Ok(hidden.len() + 3)
}

/// Tenant A: on the first boot it writes and renames a note; on the next
/// it reads it back and finds the system's records in its namespace, which
/// it may read but not change.
fn alpha() -> Result<(), &'static str> {
    let again = Handle::open("/data/policy", vfs::READ).is_ok();
    if again {
        if !holds("/data/notes/b.txt", "alpha")? {
            return Err("A's note was lost");
        }
        if !holds("/data/policy", "system")? {
            return Err("A read the policy wrongly");
        }
        vfs_refused(
            Handle::open("/data/policy", vfs::WRITE),
            vfs::Error::Denied,
            "A opened the system's file to write",
        )?;
        vfs_refused(
            vfs::remove("/data/policy"),
            vfs::Error::Denied,
            "A removed the system's file",
        )?;
        vfs_refused(
            vfs::rename("/data/policy", "/data/notes/policy"),
            vfs::Error::Denied,
            "A moved the system's file",
        )?;
        vfs_refused(
            vfs::create_file("/data/locked/file"),
            vfs::Error::Denied,
            "A created a file in the system's directory",
        )?;
    } else {
        vfs_expect(vfs::create_directory("/data/notes"), "create A's notes")?;
        put("/data/notes/a.txt", "alpha")?;
        vfs_expect(
            vfs::rename("/data/notes/a.txt", "/data/notes/b.txt"),
            "rename A's note",
        )?;
    }
    let refused = escapes()?;
    let mut listing = [0; 128];
    let (length, _) = names("/data", &mut listing)?;
    let listing = core::str::from_utf8(&listing[..length]).map_err(|_| "a listing")?;
    writeln!(
        Console,
        "Namespace A: /data holds {listing}; {refused} escapes refused{}.",
        if again {
            "; the system's records are read-only"
        } else {
            ""
        }
    )
    .map_err(|_| "console")
}

/// Tenant B: A's note is not in its namespace, and its own is.
fn beta() -> Result<(), &'static str> {
    vfs_refused(
        Handle::open("/data/notes/b.txt", vfs::READ),
        vfs::Error::NotFound,
        "B reached A's note",
    )?;
    match vfs::create_directory("/data/notes") {
        Ok(()) => put("/data/notes/beta.txt", "beta")?,
        Err(vfs::Error::Exists) => {}
        Err(_) => return Err("create B's notes"),
    }
    vfs_refused(
        Handle::open("/data/notes/a.txt", vfs::READ),
        vfs::Error::NotFound,
        "B reached A's old note",
    )?;
    let refused = escapes()?;
    let mut listing = [0; 128];
    let (length, _) = names("/data", &mut listing)?;
    let listing = core::str::from_utf8(&listing[..length]).map_err(|_| "a listing")?;
    if !holds("/data/notes/beta.txt", "beta")? {
        return Err("B's note differs");
    }
    writeln!(
        Console,
        "Namespace B: /data holds {listing}; {refused} escapes refused."
    )
    .map_err(|_| "console")
}

/// A1, below A: only its own directory inside A's namespace.
fn inner() -> Result<(), &'static str> {
    vfs_refused(
        Handle::open("/data/notes", vfs::TRAVERSE),
        vfs::Error::NotFound,
        "A1 reached A's notes",
    )?;
    if Handle::open("/data/inner.txt", vfs::READ).is_err() {
        put("/data/inner.txt", "inner")?;
    }
    if !holds("/data/inner.txt", "inner")? {
        return Err("A1's file differs");
    }
    let refused = escapes()?;
    let mut listing = [0; 128];
    let (length, _) = names("/data", &mut listing)?;
    let listing = core::str::from_utf8(&listing[..length]).map_err(|_| "a listing")?;
    writeln!(
        Console,
        "Namespace A1: /data holds {listing}; {refused} escapes refused."
    )
    .map_err(|_| "console")
}

/// Whether `path` names a file.
fn exists(path: &str) -> bool {
    Handle::open(path, vfs::READ).is_ok()
}

/// Keep A1's file open until the remover is done, signalled by `ready`.
fn holder() -> Result<(), &'static str> {
    let _open = vfs_expect(Handle::open("/data/inner.txt", vfs::READ), "hold the file")?;
    vfs_expect(vfs::create_file("/data/ready"), "signal the remover")?;
    while exists("/data/ready") {
        domain::yield_now();
    }
    Ok(())
}

/// Another task's handle keeps A1's file from removal.
fn remover() -> Result<(), &'static str> {
    while !exists("/data/ready") {
        domain::yield_now();
    }
    vfs_refused(
        vfs::remove("/data/inner.txt"),
        vfs::Error::Busy,
        "a file another task holds open was removed",
    )?;
    // The holder's exists() opens the marker. A tick can preempt it
    // before Drop closes the handle. Retry only that transient conflict.
    let mut removed = vfs::remove("/data/ready");
    for _ in 0..8 {
        if !matches!(removed, Err(vfs::Error::Busy)) {
            break;
        }
        domain::yield_now();
        removed = vfs::remove("/data/ready");
    }
    vfs_expect(removed, "release the holder")?;
    writeln!(Console, "Namespace A1: an open file stayed.").map_err(|_| "console")
}

/// Tenant C has no namespace, so no file at all.
fn outsider() -> Result<(), &'static str> {
    for (path, rights) in [
        ("/", vfs::TRAVERSE),
        ("/data", vfs::TRAVERSE),
        ("/boot", vfs::TRAVERSE),
    ] {
        vfs_refused(
            Handle::open(path, rights),
            vfs::Error::Denied,
            "a tenant without a namespace opened a path",
        )?;
    }
    vfs_refused(
        vfs::create_file("/data/c"),
        vfs::Error::Denied,
        "a tenant without a namespace created a file",
    )?;
    writeln!(Console, "Namespace C: every path refused.").map_err(|_| "console")
}

/// The disk scenario's tenants: a victim with a guarantee, a tenant with
/// limits and one that takes what is left (ADR 0129).
const OWNER_VICTIM: u64 = 301;
const OWNER_CAPPED: u64 = 302;
const OWNER_FILLER: u64 = 303;
/// Data blocks guaranteed to the victim and allowed to the capped tenant.
const VICTIM_BLOCKS: u64 = 64;
const CAPPED_BLOCKS: u64 = 64;
/// Records allowed to the capped tenant: its directory and three more.
const CAPPED_RECORDS: u64 = 4;
const BLOCK: usize = 4096;
/// The bytes of one write. The program keeps its one-page stack, so it
/// writes in the pieces it used before VFS calls grew.
const PIECE: usize = 512;

fn disk() -> Result<(), &'static str> {
    let (victim, _) = expect(domain::create(ROOT), "create the victim")?;
    let (capped, _) = expect(domain::create(ROOT), "create the capped tenant")?;
    let (filler, _) = expect(domain::create(ROOT), "create the filler")?;
    let (unbound, _) = expect(domain::create(ROOT), "create an unbound tenant")?;
    let (below, _) = expect(domain::create(victim), "create the victim's subdomain")?;
    let (nested, _) = expect(domain::create(filler), "create the filler's subdomain")?;
    for (slot, path, owner) in [
        (victim, "/data/tenants/victim", OWNER_VICTIM),
        (capped, "/data/tenants/capped", OWNER_CAPPED),
        (filler, "/data/tenants/filler", OWNER_FILLER),
    ] {
        expect(domain::namespace(slot, path, owner), "bind a disk tenant")?;
    }
    // A namespace inside the filler's, whose path is in the filler's view:
    // its quota is the filler's.
    expect(
        domain::namespace(nested, "/data/inner", OWNER_FILLER),
        "bind a nested namespace",
    )?;
    let refusals = [
        (
            unbound,
            DISK_BLOCKS,
            0,
            10,
            TASK_DENIED,
            "a tenant without a namespace got a quota",
        ),
        (
            below,
            DISK_BLOCKS,
            0,
            10,
            TASK_DENIED,
            "a subdomain set its tenant's quota",
        ),
        (
            nested,
            DISK_BLOCKS,
            0,
            10,
            TASK_DENIED,
            "a nested namespace got a quota",
        ),
        (
            ROOT,
            DISK_BLOCKS,
            0,
            10,
            TASK_DENIED,
            "the root got a quota",
        ),
        (
            capped,
            DISK_RECORDS,
            1,
            10,
            TASK_BAD_ARGUMENT,
            "records were guaranteed",
        ),
        (
            capped,
            DISK_BLOCKS,
            20,
            10,
            TASK_BAD_ARGUMENT,
            "a guarantee above its limit",
        ),
        (
            capped,
            2,
            0,
            10,
            TASK_BAD_ARGUMENT,
            "an unknown disk resource",
        ),
        (
            capped,
            DISK_BLOCKS,
            1 << 40,
            0,
            TASK_OVERCOMMIT,
            "a guarantee beyond the volume",
        ),
    ];
    for (slot, resource, guarantee, limit, status, what) in refusals {
        refused(domain::disk(slot, resource, guarantee, limit), status, what)?;
    }
    expect(
        domain::disk(victim, DISK_BLOCKS, VICTIM_BLOCKS, 0),
        "guarantee the victim blocks",
    )?;
    refused(
        domain::disk(capped, DISK_BLOCKS, u64::MAX, 0),
        TASK_OVERCOMMIT,
        "a wrapped disk reservation",
    )?;
    expect(
        domain::disk(capped, DISK_BLOCKS, 0, CAPPED_BLOCKS),
        "limit the capped tenant's blocks",
    )?;
    expect(
        domain::disk(capped, DISK_RECORDS, 0, CAPPED_RECORDS),
        "limit the capped tenant's records",
    )?;
    run_task(capped, "capped")?;
    if expect(
        domain::disk_usage(capped, DISK_BLOCKS),
        "read the capped blocks",
    )? != (CAPPED_BLOCKS, CAPPED_BLOCKS)
        || expect(
            domain::disk_usage(capped, DISK_RECORDS),
            "read the capped records",
        )? != (CAPPED_RECORDS, CAPPED_RECORDS)
    {
        return Err("the capped tenant's usage differs from its limits");
    }
    run_task(filler, "filler")?;
    let (filled, _) = expect(
        domain::disk_usage(filler, DISK_BLOCKS),
        "read the filler's blocks",
    )?;
    // Nothing is left to guarantee.
    refused(
        domain::disk(filler, DISK_BLOCKS, 1, 0),
        TASK_OVERCOMMIT,
        "a guarantee was given from a full volume",
    )?;
    // The victim's subdomain writes within the victim's guarantee.
    run_task(below, "claimer")?;
    let (claimed, _) = expect(
        domain::disk_usage(below, DISK_BLOCKS),
        "read the victim's blocks",
    )?;
    if claimed < VICTIM_BLOCKS {
        return Err("the victim did not get its guarantee");
    }
    writeln!(
        Console,
        "Disk quotas: the capped tenant held {CAPPED_BLOCKS} blocks and {CAPPED_RECORDS} records, the filler took {filled} blocks, and the victim then wrote {claimed}; 9 settings refused."
    )
    .map_err(|_| "console")
}

fn run_task(slot: u64, role: &str) -> Result<(), &'static str> {
    let task = expect(domain::spawn(slot, role), "spawn a disk task")?;
    if expect(domain::wait(task), "wait for a disk task")? != TASK_EXITED {
        return Err("a disk task failed");
    }
    Ok(())
}

/// Append blocks of `byte` to `path` until a write fails, and return the
/// whole blocks written and the error.
fn fill(path: &str, byte: u8, most: u64) -> Result<(u64, vfs::Error), &'static str> {
    vfs_expect(vfs::create_file(path), "create a file to fill")?;
    let mut file = vfs_expect(Handle::open(path, vfs::WRITE), "open a file to fill")?;
    let chunk = [byte; PIECE];
    let mut blocks = 0;
    loop {
        if blocks == most {
            return Err("a fill did not stop");
        }
        for _ in 0..BLOCK / PIECE {
            // Each write copies its block, so the volume may fill inside
            // one; a quota stops a write that would add a block.
            if let Err(error) = file.write(&chunk) {
                return Ok((blocks, error));
            }
        }
        blocks += 1;
    }
}

/// The capped tenant stops at its block limit and its record limit.
fn capped() -> Result<(), &'static str> {
    let (blocks, error) = fill("/data/big", 1, 1000)?;
    if (blocks, error) != (CAPPED_BLOCKS, vfs::Error::OverQuota) {
        return Err("the capped tenant passed its block limit");
    }
    // Its directory and the file are two records; two more fit.
    for name in ["/data/r1", "/data/r2"] {
        vfs_expect(vfs::create_file(name), "create a record within the limit")?;
    }
    vfs_refused(
        vfs::create_file("/data/r3"),
        vfs::Error::OverQuota,
        "the capped tenant passed its record limit",
    )?;
    writeln!(
        Console,
        "Disk capped: stopped at {blocks} blocks and 4 records."
    )
    .map_err(|_| "console")
}

/// The filler takes every block it may.
fn filler() -> Result<(), &'static str> {
    let (blocks, error) = fill("/data/big", 2, 100_000)?;
    if error != vfs::Error::Full {
        return Err("the filler stopped for another reason");
    }
    writeln!(Console, "Disk filler: took {blocks} blocks.").map_err(|_| "console")
}

/// The victim's subdomain writes its tenant's whole guarantee.
fn claimer() -> Result<(), &'static str> {
    vfs_expect(vfs::create_file("/data/claim"), "create the victim's file")?;
    let mut file = vfs_expect(
        Handle::open("/data/claim", vfs::WRITE),
        "open the victim's file",
    )?;
    let chunk = [3; PIECE];
    for _ in 0..VICTIM_BLOCKS as usize * BLOCK / PIECE {
        vfs_expect(
            file.write(&chunk),
            "the victim could not write its guarantee",
        )?;
    }
    writeln!(
        Console,
        "Disk victim: wrote {VICTIM_BLOCKS} guaranteed blocks."
    )
    .map_err(|_| "console")
}

/// The disk I/O scenario's tenants (ADR 0130).
const OWNER_IO_VICTIM: u64 = 401;
const OWNER_IO_ADVERSARY: u64 = 402;
const OWNER_IO_CAPPED: u64 = 403;
/// How long each phase's writers run together, in milliseconds, and how
/// long the supervisor allows for starting them first.
const IO_PHASE_MS: u64 = 800;
const IO_START_MS: u64 = 400;
/// The adversary's writers.
const IO_ADVERSARIES: usize = 4;
/// Milliseconds per I/O period.
const IO_PERIOD_MS: u64 = 100;
/// The adversary's CPU guarantee, of a period of 100 ms on one CPU.
const IO_ADVERSARY_CPU_US: u64 = 70_000;

/// What one tenant did in a phase: requests and sectors per period.
#[derive(Clone, Copy, Default)]
struct Rate {
    requests: u64,
    sectors: u64,
}

fn io_totals(slot: u64) -> Result<(u64, u64), &'static str> {
    let (requests, _) = expect(
        domain::io_usage(slot, IO_REQUESTS),
        "read disk I/O requests",
    )?;
    let (sectors, _) = expect(domain::io_usage(slot, IO_SECTORS), "read disk I/O sectors")?;
    Ok((requests, sectors))
}

/// Run `writers` writers in each tenant for a phase and return each
/// tenant's rate. Every writer waits for one start time and writes until
/// one end time, `IO_PHASE_MS` later, so that the rates share a window.
// Kept out of `main`, whose frame every role shares on a small stack.
#[inline(never)]
fn io_phase<const N: usize>(tenants: [(u64, usize, &str); N]) -> Result<[Rate; N], &'static str> {
    let mut before = [(0, 0); N];
    for (index, &(slot, _, _)) in tenants.iter().enumerate() {
        before[index] = io_totals(slot)?;
    }
    let start = expect(domain::clock(), "read the clock")? + IO_START_MS * 1_000_000;
    let end = start + IO_PHASE_MS * 1_000_000;
    #[cfg(feature = "period-probe")]
    for &(slot, _, _) in &tenants {
        expect(domain::observe(slot, start, end), "arm disk")?;
    }
    let mut tasks = [0_u64; 8];
    let mut count = 0;
    for &(slot, writers, prefix) in &tenants {
        for writer in 0..writers {
            let mut line = [0_u8; 64];
            let mut cursor = Cursor {
                bytes: &mut line,
                length: 0,
            };
            write!(cursor, "writer /data/{prefix}{writer} {start} {end}").map_err(|_| "format")?;
            let length = cursor.length;
            let arguments = core::str::from_utf8(&line[..length]).map_err(|_| "utf8")?;
            tasks[count] = expect(domain::spawn(slot, arguments), "spawn a writer")?;
            count += 1;
        }
    }
    if expect(domain::clock(), "read the clock")? >= start {
        return Err("the writers were not spawned before their start");
    }
    for &task in &tasks[..count] {
        if expect(domain::wait(task), "wait for a writer")? != TASK_EXITED {
            return Err("a writer failed");
        }
    }
    #[cfg(feature = "period-probe")]
    for &(slot, _, prefix) in &tenants {
        let _ = writeln!(Console, "Period writer {prefix}");
        if expect(domain::observe(slot, 0, 0), "disk periods")? < 5 {
            return Err("short disk run");
        }
    }
    let mut rates = [Rate::default(); N];
    for (index, &(slot, _, _)) in tenants.iter().enumerate() {
        let (requests, sectors) = io_totals(slot)?;
        rates[index] = Rate {
            requests: (requests - before[index].0) * IO_PERIOD_MS / IO_PHASE_MS,
            sectors: (sectors - before[index].1) * IO_PERIOD_MS / IO_PHASE_MS,
        };
    }
    Ok(rates)
}

struct Cursor<'a> {
    bytes: &'a mut [u8],
    length: usize,
}

impl Write for Cursor<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.length + text.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

// Kept out of `main`, whose frame every role shares on a small stack.
#[inline(never)]
fn io() -> Result<(), &'static str> {
    let (victim, _) = expect(domain::create(ROOT), "create the I/O victim")?;
    let (adversary, _) = expect(domain::create(ROOT), "create the I/O adversary")?;
    let (capped, _) = expect(domain::create(ROOT), "create the capped I/O tenant")?;
    for (slot, path, owner) in [
        (victim, "/data/tenants/victim", OWNER_IO_VICTIM),
        (adversary, "/data/tenants/adversary", OWNER_IO_ADVERSARY),
        (capped, "/data/tenants/capped", OWNER_IO_CAPPED),
    ] {
        expect(domain::namespace(slot, path, owner), "bind an I/O tenant")?;
    }
    let [alone] = io_phase([(victim, 1, "v")])?;
    let [flood] = io_phase([(adversary, IO_ADVERSARIES, "a")])?;
    // The adversary holds most of the CPU, which its synchronous disk
    // calls spend: without disk I/O settings it takes the device.
    expect(
        domain::configure_cpu(adversary, IO_ADVERSARY_CPU_US, CPU_PERIOD_US),
        "guarantee the adversary CPU time",
    )?;
    let [starved, flooding] = io_phase([(victim, 1, "v"), (adversary, IO_ADVERSARIES, "a")])?;
    writeln!(
        Console,
        "Disk I/O: alone the victim made {} requests and {} sectors per period, the adversary {} and {}; together {} and {} against {} and {}.",
        alone.requests,
        alone.sectors,
        flood.requests,
        flood.sectors,
        starved.requests,
        starved.sectors,
        flooding.requests,
        flooding.sectors
    )
    .map_err(|_| "console")?;
    // The capacity is three quarters of what the adversary's writers
    // reached, as an operator would state it with a margin; the victim is
    // guaranteed half of the capacity.
    let capacity = Rate {
        requests: flood.requests * 3 / 4,
        sectors: flood.sectors * 3 / 4,
    };
    let guarantee = Rate {
        requests: capacity.requests / 2,
        sectors: capacity.sectors / 2,
    };
    let refusals = [
        (
            ROOT,
            IO_REQUESTS,
            capacity.requests,
            5,
            TASK_BAD_ARGUMENT,
            "the root got a limit",
        ),
        (
            victim,
            IO_REQUESTS,
            1,
            0,
            TASK_OVERCOMMIT,
            "a guarantee without a capacity",
        ),
        (victim, 2, 0, 10, TASK_BAD_ARGUMENT, "an unknown I/O unit"),
        (
            adversary,
            IO_SECTORS,
            20,
            10,
            TASK_BAD_ARGUMENT,
            "an I/O guarantee above its limit",
        ),
    ];
    for (slot, unit, guarantee, limit, status, what) in refusals {
        refused(domain::io(slot, unit, guarantee, limit), status, what)?;
    }
    expect(
        domain::io(ROOT, IO_REQUESTS, capacity.requests, 0),
        "set the request capacity",
    )?;
    expect(
        domain::io(ROOT, IO_SECTORS, capacity.sectors, 0),
        "set the sector capacity",
    )?;
    refused(
        domain::io(victim, IO_REQUESTS, capacity.requests + 1, 0),
        TASK_OVERCOMMIT,
        "a guarantee beyond the capacity",
    )?;
    expect(
        domain::io(victim, IO_REQUESTS, guarantee.requests, 0),
        "guarantee the victim requests",
    )?;
    expect(
        domain::io(victim, IO_SECTORS, guarantee.sectors, 0),
        "guarantee the victim sectors",
    )?;
    for unit in [IO_REQUESTS, IO_SECTORS] {
        refused(
            domain::io(adversary, unit, u64::MAX, 0),
            TASK_OVERCOMMIT,
            "a wrapped sibling I/O guarantee",
        )?;
    }
    let [kept, held] = io_phase([(victim, 1, "v"), (adversary, IO_ADVERSARIES, "a")])?;
    writeln!(
        Console,
        "Disk I/O: with a guarantee of {} requests and {} sectors, the victim made {} and {} against {} and {}.",
        guarantee.requests,
        guarantee.sectors,
        kept.requests,
        kept.sectors,
        held.requests,
        held.sectors
    )
    .map_err(|_| "console")?;
    // The capped tenant is limited to an eighth of the capacity.
    let limit = Rate {
        requests: capacity.requests / 8,
        sectors: capacity.sectors / 8,
    };
    expect(
        domain::io(capped, IO_REQUESTS, 0, limit.requests),
        "limit the capped requests",
    )?;
    expect(
        domain::io(capped, IO_SECTORS, 0, limit.sectors),
        "limit the capped sectors",
    )?;
    let [limited] = io_phase([(capped, 2, "c")])?;
    let (_, peak_requests) = expect(
        domain::io_usage(capped, IO_REQUESTS),
        "read the capped peak",
    )?;
    let (_, peak_sectors) = expect(domain::io_usage(capped, IO_SECTORS), "read the capped peak")?;
    writeln!(
        Console,
        "Disk I/O: limited to {} requests and {} sectors, the capped tenant made {} and {}, at most {} and {} in a period.",
        limit.requests, limit.sectors, limited.requests, limited.sectors, peak_requests, peak_sectors
    )
    .map_err(|_| "console")?;
    // One line for the host to check, each pair requests then sectors per
    // period.
    writeln!(
        Console,
        "Disk I/O result: capacity {} {}; starved {} {}; guarantee {} {}; kept {} {}; held {} {}; limit {} {}; peak {} {}; refused 7.",
        capacity.requests,
        capacity.sectors,
        starved.requests,
        starved.sectors,
        guarantee.requests,
        guarantee.sectors,
        kept.requests,
        kept.sectors,
        held.requests,
        held.sectors,
        limit.requests,
        limit.sectors,
        peak_requests,
        peak_sectors
    )
    .map_err(|_| "console")?;
    expect(domain::destroy(victim), "release old shares")?;
    let (parent, _) = expect(domain::create(ROOT), "sibling parent")?;
    expect(
        domain::namespace(parent, "/data/tenants/siblings", 476),
        "sibling directory",
    )?;
    sibling_io(parent)
}

/// Saturate a common parent through two independent child domains. Both
/// inherit the same namespace but write distinct files.
#[inline(never)]
fn sibling_io(parent: u64) -> Result<(), &'static str> {
    expect(
        domain::io(parent, IO_REQUESTS, 4, 4),
        "parent request ceiling",
    )?;
    expect(
        domain::io(parent, IO_SECTORS, 256, 256),
        "parent sector ceiling",
    )?;
    let (a, _) = expect(domain::create(parent), "first child")?;
    let (b, _) = expect(domain::create(parent), "second child")?;
    for child in [a, b] {
        expect(domain::io(child, IO_REQUESTS, 2, 4), "child requests")?;
        expect(domain::io(child, IO_SECTORS, 64, 256), "child sectors")?;
    }
    // Use a dedicated parent. Counters include warm-up, so its historical
    // peak must also stay inside both caps.
    let pair = [(a, 1, "left"), (b, 1, "right")];
    io_phase(pair)?;
    let [left, right] = io_phase(pair)?;
    let (_, requests) = expect(domain::io_usage(parent, IO_REQUESTS), "request peak")?;
    let (_, sectors) = expect(domain::io_usage(parent, IO_SECTORS), "sector peak")?;
    writeln!(
        Console,
        "Sibling I/O: left {} {}, right {} {}, parent peak {} {}.",
        left.requests, left.sectors, right.requests, right.sectors, requests, sectors
    )
    .map_err(|_| "console")?;
    if requests > 4
        || sectors > 256
        || left.requests < 2
        || right.requests < 2
        || left.sectors < 64
        || right.sectors < 64
    {
        return Err("sibling delivery");
    }
    Ok(())
}

/// Overwrite the first 512 bytes of `path` from clock time `start` until
/// `end`, in nanoseconds. Creating and opening the file come before the
/// start.
// Kept out of `main`, whose frame every role shares on a small stack.
#[inline(never)]
fn writer(path: &str, start: &str, end: &str) -> Result<(), &'static str> {
    let start: u64 = start.parse().map_err(|_| "a writer's start")?;
    let end: u64 = end.parse().map_err(|_| "a writer's end")?;
    match vfs::create_file(path) {
        Ok(()) | Err(vfs::Error::Exists) => {}
        Err(_) => return Err("create a writer's file"),
    }
    let mut file = vfs_expect(Handle::open(path, vfs::WRITE), "open a writer's file")?;
    let block = [9_u8; PIECE];
    while expect(domain::clock(), "read the clock")? < start {
        domain::yield_now();
    }
    while expect(domain::clock(), "read the clock")? < end {
        vfs_expect(file.seek(0), "seek a writer's file")?;
        match file.write(&block) {
            Ok(PIECE) => {}
            // A transaction that could not fit the remaining sector window
            // leaves the cursor unchanged. Recheck the phase deadline.
            Err(vfs::Error::Busy) => domain::yield_now(),
            _ => return Err("write a writer's file"),
        }
    }
    Ok(())
}
