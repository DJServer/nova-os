//! The resource-domain supervisor that the boot console's `run domains`
//! starts (ADR 0094). It holds the root domain's capability, builds two
//! tenants with a subdomain, starts tasks in them, destroys a tenant with a
//! running task and checks that each tenant reaches only its own domain.
//! It also reads the frames charged to each domain as tasks start, grow
//! their heaps and end and as buffers come and go (ADR 0095).
//!
//! The same image runs as a tenant task: `spin` yields until it is
//! cancelled, `heap` grows its heap and then spins, and `tenant` probes
//! what its member capability allows.

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_abi::{
    domains::rights,
    user::{TASK_BUSY, TASK_CANCELLED, TASK_DENIED, TASK_EXITED, TASK_NOT_FOUND},
};
use nova_user::{
    console::Console,
    domain::{self, Memory, Usage},
    process::{self, Args},
};

nova_user::entry!(main);

/// The supervisor's capability slot for the root domain.
const ROOT: u64 = 0;
/// A tenant's capability slot for its own domain.
const OWN: u64 = 0;

fn main(args: Args<'_>) -> u64 {
    let result = match args.arguments() {
        ["spin"] => spin(),
        ["heap"] => heap(),
        ["tenant"] => tenant(),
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
/// Pages of the supervisor's shared buffer.
const BUFFER_PAGES: u64 = 2;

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
    if frames_a.own != 0 || frames_a1.own != frames_a.total || frames_a.total == 0 {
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
    for _ in 0..1000 {
        if grown.total != frames_a.total {
            break;
        }
        domain::yield_now();
        grown = memory(c, "read tenant C's frames")?;
    }
    let _ = writeln!(Console, "Domains: tenant C grew to {} frames.", grown.total);
    if grown.total != frames_a.total + HEAP_PAGES || grown.own != grown.total {
        return Err("tenant C's heap is not charged to it");
    }
    let (tasks, _) = expect(domain::destroy(c), "destroy tenant C")?;
    if tasks != 1 || expect(domain::wait(again), "collect C")? != TASK_CANCELLED {
        return Err("tenant C was not torn down");
    }
    let _ = writeln!(Console, "Domains: tenant C reused the freed resources.");

    // A shared buffer is charged to its creator's domain.
    let buffer = expect(domain::create_buffer(BUFFER_PAGES), "create a buffer")?;
    let with_buffer = memory(ROOT, "read the root with a buffer")?;
    let _ = writeln!(
        Console,
        "Domains: a {BUFFER_PAGES}-page buffer raised the root to {} frames.",
        with_buffer.total
    );
    if with_buffer.total != start.total + BUFFER_PAGES {
        return Err("the buffer is not charged to the system domain");
    }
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
    let end = memory(ROOT, "read the root's frames at the end")?;
    let _ = writeln!(Console, "Domains: root holds {} frames again.", end.total);
    if end != start {
        return Err("frames remain charged after teardown");
    }
    Ok(())
}

/// Yield until the domain is destroyed, which cancels this task.
fn spin() -> Result<(), &'static str> {
    loop {
        domain::yield_now();
    }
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
    expect(domain::destroy(child), "destroy the tenant subdomain")?;
    // Its capability slots and the domain table are bounded.
    let mut created = [0; 4];
    let mut count = 0;
    loop {
        match domain::create(OWN) {
            Ok((slot, _)) if count < created.len() => {
                created[count] = slot;
                count += 1;
            }
            Err(TASK_BUSY) => break,
            _ => return Err("unexpected answer to a subdomain request"),
        }
    }
    for &slot in &created[..count] {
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
