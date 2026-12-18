//! Milestones 094 to 104: run the resource-domain supervisor from the boot
//! console and check the domain tree, spawns into domains, cancellation at
//! teardown, stale capabilities, a tenant confined to its own domain, the
//! frames charged to each domain, a victim's memory guarantee against an
//! adversary that takes every other frame, the same for task slots and
//! domains inside a limited pool, a tree that grows until its record pages
//! fill memory, the depth limit, capability tables beyond four slots and
//! task records in kernel object pages beyond the fixed slots, and tenant
//! mailboxes that carry a request and a reply.

use std::path::Path;

use super::Guest;
use crate::Result;

pub fn test(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "domains")?;
    guest.prompt(1)?;
    // Each run starts from a fresh tree, so a second run repeats the first.
    for run in 1..=2 {
        let trace = guest.command(b"run domains\r", run)?;
        verify(&trace)
            .map_err(|error| format!("run {run}: {error}. See {}", guest.log.display()))?;
        if trace.contains("AP loans: ") {
            return Err("a single-CPU guest lent a task to an AP".into());
        }
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;

    smp_case(disk, "domains-smp").map(|_| ())
}

/// Repeat the original mixed workload without changing its wake threshold.
pub fn test_wakes(disk: &Path) -> Result<()> {
    let mut failed = Vec::new();
    let mut exercised = false;
    for round in 1..=5 {
        let case = format!("domains-wake-{round}");
        match smp_case(disk, &case) {
            Ok(local) => exercised |= local != 0,
            Err(error) => {
                eprintln!("{case}: {error}");
                failed.push(case);
            }
        }
    }
    if !failed.is_empty() {
        return Err(format!("failed wake cases: {failed:?}").into());
    }
    if !exercised {
        return Err("no in-slice AP yield across five wake guests".into());
    }
    Ok(())
}

fn smp_case(disk: &Path, case: &str) -> Result<u64> {
    // With four CPUs, idle APs run the children's user time, and the BSP
    // takes lent children back to wait for, cancel or change them
    // (ADR 0112).
    let command = crate::qemu_with_cpus(disk, 128, "none", 4)?;
    let mut guest = Guest::start_configured(command, disk, case, false)?;
    guest.prompt(1)?;
    let trace = guest.command(b"run domains\r", 1)?;
    let log = guest.log.clone();
    super::four_cpus(verify(&trace), &log)?;
    // The compute tasks run long enough for APs to preempt their slices.
    let loans = super::four_cpus(super::verify_loans(&trace), &log)?;
    if loans.preempted == 0 {
        return Err(format!(
            "four CPUs: no AP preempted a lent compute slice. See {}",
            guest.log.display()
        )
        .into());
    }
    // The relay task's mailbox calls and yields are served on its AP
    // (ADR 0113).
    if loans.served == 0 {
        return Err(format!(
            "four CPUs: no AP served a lent task's call. See {}",
            guest.log.display()
        )
        .into());
    }
    let budgets = numbers_after(&trace, "AP reserved cycles: ")?;
    if !matches!(budgets[..], [issued,settled] if issued>0 && issued==settled) {
        return Err(format!("missing or unbalanced AP reservations {budgets:?}").into());
    }
    let quota = numbers_after(&trace, "Idle without loans: ")?;
    let [ticks, wakes] = quota[..] else {
        return Err("malformed idle classification".into());
    };
    let skips = numbers_after(&trace, "BSP local quota ticks: ")?;
    if !matches!(skips[..], [n] if n > 0 && n <= ticks) {
        return Err(format!("missing or impossible local quota ticks {skips:?} of {ticks}").into());
    }
    if 2 * loans.wakes <= loans.idle_ticks {
        eprintln!(
            "{case}: mixed wake ratio missed, AP {} PIT {}, without loans AP {wakes} PIT {ticks}",
            loans.wakes, loans.idle_ticks
        );
    }
    // While the supervisor waits for the relay, the BSP idles beside it
    // instead of calling it back, and the relay's waits are served on its
    // AP (ADR 0115). The idle BSP halts, and the relay's AP wakes it
    // more often than PIT ticks during lent work (ADR 0116). A missing
    // acknowledgement lets only the first wake through.
    if loans.idled == 0
        || loans.waited == 0
        || !wakes_dominate(loans.wakes, loans.idle_ticks, wakes, ticks)
    {
        return Err(format!(
            "four CPUs: the BSP idled {} times and was woken {} times by APs and {} times by the PIT, and APs served {} waits. See {}",
            loans.idled,
            loans.wakes,
            loans.idle_ticks,
            loans.waited,
            guest.log.display()
        )
        .into());
    }
    println!(
        "Domains: APs ran {} slices of ordinary tasks, {} preempted, and served {} calls, {} of them mailbox waits and {} heap changes, on four CPUs; the BSP idled {} times, woken {} times by APs and {} times by the PIT, and recalled {} running tasks.",
        loans.slices,
        loans.preempted,
        loans.served,
        loans.waited,
        loans.heaps,
        loans.idled,
        loans.wakes,
        loans.idle_ticks,
        loans.recalled
    );
    // The supervisor's children exit on their APs (ADR 0120).
    if loans.exited == 0 {
        return Err(format!("four CPUs: no child exited on an AP. See {}", log.display()).into());
    }
    println!("Domains: {} children exited on their APs.", loans.exited);
    // Ordinary tasks join their APs' run queues (ADR 0118).
    let time = super::four_cpus(super::verify_cpu_time(&trace), &log)?;
    if time.aps == 0 {
        return Err(format!(
            "four CPUs: no CPU time was charged on an AP. See {}",
            guest.log.display()
        )
        .into());
    }
    let placement = super::four_cpus(super::verify_placement(&trace), &log)?;
    if placement.own == 0 {
        return Err(format!(
            "four CPUs: {} tasks were queued on APs, which took {} from their own queues. See {}",
            placement.placed,
            placement.own,
            log.display()
        )
        .into());
    }
    super::four_cpus(super::verify_runtime_lock(&trace, 2), &log)?;
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    let local = crate::serial_value(&trace, "AP yields within slice: ")?.parse::<u64>()?;
    if local > loans.served.saturating_sub(loans.yielded) {
        return Err("AP yields exceed served calls".into());
    }
    Ok(local)
}

fn verify(trace: &str) -> Result<()> {
    if !trace.starts_with("run domains\r\nStarting domains.\r\n")
        || !trace.ends_with("\r\nDomains completed.\r\n")
        || trace.contains("FAILED")
        || trace.contains("User FAULT")
        || trace.contains("PANIC")
    {
        return Err("the domain supervisor did not complete".into());
    }
    // The supervisor's own steps happen in this order; the tenant task runs
    // beside them.
    in_order(
        trace,
        &[
            "Domains: root holds ",
            "Domains: root holds 2 domains and 1 task.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=0 task=1",
            "Domain create: id=4 parent=2 task=1",
            "Task spawn: id=2 executable=0 ",
            "Domain spawn: task=2 domain=4",
            "Task spawn: id=3 executable=0 ",
            "Domain spawn: task=3 domain=3",
            "Domains: tenant A holds 2 domains and 1 task.",
            "Domains: tenant A holds ",
            "Task cancel: id=2",
            "Domain destroy: id=2 domains=2 tasks=1",
            "Domains: destroyed tenant A with 2 domains and 1 task.",
            "Domains: capabilities of tenant A are stale.",
            "Domain destroy: id=3 domains=1 tasks=0",
            "Domain create: id=2 parent=0 task=1",
            "Task spawn: id=4 executable=0 ",
            "Domain spawn: task=4 domain=2",
            "Domains: tenant C grew to ",
            "Task cancel: id=4",
            "Domain destroy: id=2 domains=1 tasks=1",
            "Domains: tenant C reused the freed resources.",
            "Buffer create: ",
            "Domains: a 2-page buffer raised the root to ",
            "Buffer create: ",
            "Buffer create: ",
            "Buffer create: ",
            "Buffer create: ",
            "Buffer create: ",
            "Buffer create: ",
            "Domains: the supervisor holds 7 buffers; their records raised the root to ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Buffer destroy: ",
            "Domains: the root is permanent; only the system domain remains.",
            "Domains: the tree holds at most 48 frames.",
            "Domain configure refused: frames guarantee=21 limit=20 status=12",
            "Domain configure: id=2 frames guarantee=20 limit=20",
            "Domain configure refused: frames guarantee=16 limit=48 status=40",
            "Domain configure refused: frames guarantee=0 limit=49 status=40",
            "Domains: the victim is guaranteed 20 frames; 15 remain to guarantee.",
            "Domain spawn: task=5 domain=3",
            "Domains: the adversary holds 15 frames; only the victim's guarantee is free.",
            "Domain spawn: task=6 domain=2",
            "Domains: the victim allocated its guarantee of 20 frames, then met its limit.",
            "Task child: id=6 exited",
            "Task cancel: id=5",
            "Domain destroy: id=3 domains=1 tasks=1 frames=15",
            "Domain destroy: id=2 domains=1 tasks=0 frames=0",
            "Domain configure: id=2 frames guarantee=36 limit=48",
            "Domains: teardown returned every guarantee.",
            "Domains: the tree holds at most 1277 tasks and 1022 domains.",
            "Domain create: id=2 parent=0 task=1",
            "Domain configure: id=2 tasks guarantee=1 limit=2",
            "Domain configure: id=2 domains guarantee=2 limit=6",
            "Domain create: id=3 parent=2 task=1",
            "Domain create: id=4 parent=2 task=1",
            "Domain configure: id=3 tasks guarantee=1 limit=1",
            "Domain configure: id=3 domains guarantee=2 limit=2",
            "Domain configure: id=3 grants guarantee=0 limit=0",
            "Domain configure refused: tasks guarantee=1 limit=2 status=40",
            "Domains: the victim is guaranteed 1 task and 2 domains.",
            "Domain spawn: task=7 domain=4",
            "Domain create: id=5 parent=4 ",
            "Domain create: id=6 parent=4 ",
            "Domains: the adversary created 2 subdomains before the pool refused.",
            "Task child: id=7 exited",
            "Domains: the adversary holds 2 subdomains; the pool holds 4 of 6.",
            "Domain spawn: task=8 domain=4",
            "Buffer create: ",
            "Buffer grant: id=8 ",
            "Domain spawn: task=9 domain=3",
            "Domain create: id=7 parent=3 ",
            "Domain create: id=8 parent=3 ",
            "Domains: the victim created its 2 guaranteed subdomains, then met its limit.",
            "Task child: id=9 exited",
            "Domain spawn: task=10 domain=3",
            "Domains: the victim holds its task and 2 domains; its grant limit holds.",
            "Buffer release: id=8 ",
            "Task cancel: id=8",
            "Domain destroy: id=4 domains=3 tasks=1 frames=14",
            "Task cancel: id=10",
            "Domain destroy: id=3 domains=3 tasks=1 frames=14",
            "Domain destroy: id=2 domains=1 tasks=0 frames=0",
            "Buffer destroy: ",
            "Domains: teardown returned every task slot, domain entry and grant.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=2 task=1",
            "Domain create: id=38 parent=2 task=1",
            "Domains: one tenant holds 37 domains in 36 record frames; the tree holds 48 of 48 frames.",
            "Domains: the supervisor holds 38 capabilities, the last in slot 37.",
            "Domain destroy: id=2 domains=37 tasks=0 frames=36",
            "Domains: teardown returned 37 domains and their record frames.",
            "Domain create: id=2 parent=0 task=1",
            "Domain create: id=3 parent=2 task=1",
            "Domain create: id=4 parent=3 task=1",
            "Domain create: id=9 parent=8 task=1",
            "Domains: a chain of 8 domains below the root cannot grow deeper.",
            "Domain destroy: id=2 domains=8 tasks=0 frames=7",
            "Domain create: id=2 parent=0 task=1",
            "Domain spawn: task=11 domain=2",
            "Domain spawn: task=12 domain=2",
            "Domain spawn: task=13 domain=2",
            "Domains: the supervisor runs 3 children at once; each holds 12 frames with its record.",
            "Task cancel: id=11",
            "Task cancel: id=12",
            "Task cancel: id=13",
            "Domain destroy: id=2 domains=1 tasks=3 frames=36",
            "Domains: teardown cancelled 3 children and returned their records.",
            "Domain create: id=2 parent=0 task=1",
            "Domain configure: id=2 mailboxes guarantee=0 limit=2",
            "Mailbox create: handle=2 domain=2 ",
            "Mailbox create: handle=3 domain=2 ",
            "Mailbox send: handle=2 value=41",
            "Domain spawn: task=14 domain=2",
            "Mailbox grant: handle=3 id=14 rights=s",
            "Mailbox grant: handle=2 id=14 rights=r",
            "Mailbox receive: handle=2 value=41",
            "Mailbox send: handle=3 value=42",
            "Mailbox receive: handle=3 value=42",
            "Domains: a tenant's mailboxes carried 41 and 42; it holds 2 mailboxes and 2 grants.",
            "Mailbox release: handle=2 id=14",
            "Mailbox release: handle=3 id=14",
            "Task cancel: id=14",
            "Mailbox destroy: handle=2 revoked=0",
            "Mailbox destroy: handle=3 revoked=0",
            "Domain destroy: id=2 domains=1 tasks=1 frames=14",
            "Domains: teardown destroyed both mailboxes; their handles are unknown.",
            "Domain create: id=2 parent=0 task=1",
            "Domain configure: id=2 mailboxes guarantee=1 limit=3",
            "Domain configure: id=3 mailboxes guarantee=1 limit=1",
            "Mailbox create: handle=4 domain=4 ",
            "Mailbox create: handle=5 domain=4 ",
            "Mailbox create: handle=6 domain=3 ",
            "Domains: the adversary created 2 mailboxes; the victim still got its guaranteed one.",
            "Mailbox destroy: handle=4 revoked=0",
            "Mailbox destroy: handle=5 revoked=0",
            "Mailbox destroy: handle=6 revoked=0",
            "Domain destroy: id=2 domains=3 tasks=0 frames=5",
            "Domains: root holds ",
        ],
    )?;
    // Only the victim's guaranteed domains stopped the adversary: it
    // created exactly the two the pool had left.
    let (_, objects) = trace
        .split_once("Domains: teardown returned every guarantee.")
        .ok_or("missing the object phase")?;
    let (pool, after) = objects
        .split_once("Domains: teardown returned every task slot, domain entry and grant.")
        .ok_or("missing the scale phase")?;
    let bred = pool
        .lines()
        .filter(|line| line.starts_with("Domain create: ") && line.contains(" parent=4 "))
        .count();
    if bred != 2 {
        return Err(format!("the adversary created {bred} subdomains, not 2").into());
    }
    // The scale tenant's domains fill every free frame, one record each,
    // each a child of the tenant.
    let (scale, _) = after
        .split_once("Domains: teardown returned 37 domains")
        .ok_or("missing the scale teardown")?;
    if scale.matches(" parent=2 task=1").count() != 36 {
        return Err("the scale tenant did not hold 36 children".into());
    }
    in_order(
        trace,
        &[
            "Domain spawn: task=3 domain=3",
            " frames guarantee=0 limit=1\n",
            "Domain configure refused: frames guarantee=1 limit=1 status=40",
            "Domains: tenant B is confined to its domain.",
            "Task child: id=3 exited",
            "Domain destroy: id=3 domains=1 tasks=0",
        ],
    )?;
    // The tenant's subdomains come from its own domain, never the root.
    let (tenant_b, _) = trace
        .split_once("Domain destroy: id=3 domains=1 tasks=0")
        .ok_or("missing tenant B's teardown")?;
    for line in tenant_b.lines().filter(|line| line.contains("task=3")) {
        if line.starts_with("Domain create:") && !line.contains(" parent=3 ") {
            return Err(format!("the tenant created a domain outside its own: {line}").into());
        }
    }
    // The adversary stops only when memory runs out, beside the supervisor.
    in_order(
        trace,
        &[
            "Mailbox create: handle=1 domain=2 ",
            "Domain spawn: task=5 domain=3",
            "Domains: the adversary grew 1 heap pages before memory ran out.",
            "Mailbox send: handle=1 value=1",
            "Mailbox receive: handle=1 value=1",
            "Task cancel: id=5",
            "Mailbox destroy: handle=1 revoked=0",
        ],
    )?;
    // The adversary may report before or after its grant, but sends after.
    in_order(
        trace,
        &[
            "Mailbox grant: handle=1 id=5 rights=s",
            "Mailbox send: handle=1 value=1",
        ],
    )?;
    verify_timed(trace)?;
    verify_limited(trace)?;
    if !trace.contains("\nDomains: two tenant tasks computed matching checksums.\r\n") {
        return Err("the compute tasks did not report matching checksums".into());
    }
    // The relay's replies follow its requests in order (ADR 0113).
    let (_, relay) = trace
        .split_once("\nDomains: two tenant tasks computed matching checksums.\r\n")
        .ok_or("missing the relay phase")?;
    let relay = relay
        .split_once(
            "\nDomains: a relay task answered 8 requests through its tenant's mailboxes.\r\n",
        )
        .ok_or("the relay task did not answer its requests")?
        .0;
    let exchanged: Vec<String> = (100..108)
        .flat_map(|value| {
            [
                format!("Mailbox send: handle=7 value={value}\n"),
                format!("Mailbox receive: handle=7 value={value}\n"),
                format!("Mailbox send: handle=8 value={}\n", value + 1),
                format!("Mailbox receive: handle=8 value={}\n", value + 1),
            ]
        })
        .collect();
    let exchanged: Vec<&str> = exchanged.iter().map(String::as_str).collect();
    in_order(relay, &exchanged)?;
    // The relay's last wait parks it, after which a wait no task can answer
    // ends empty and destroying the request mailbox ends the relay's wait
    // (ADR 0114).
    in_order(
        relay,
        &[
            "Mailbox send: handle=8 value=108\n",
            "Mailbox wait: handle=7\n",
            "Mailbox wait: handle=9 empty\n",
            "Mailbox destroy: handle=7 revoked=1\n",
            "Mailbox wait: handle=7 ended\n",
            "Mailbox destroy: handle=9 revoked=0\n",
        ],
    )?;
    if !trace.contains(
        "\nDomains: a wait no task could answer ended empty, and destroying a mailbox ended the relay's wait.\r\n",
    ) {
        return Err("the relay's waits did not end as expected".into());
    }
    // Ten cancels, and the busy task of the CPU time check (ADR 0121).
    if trace.matches("Task cancel: ").count() != 11 {
        return Err("teardown cancelled the wrong number of tasks".into());
    }
    // The cancelled spinner's frames return, and tenant C takes them again.
    let cancelled = number_after(trace, "Task 5 reclaim: ", " frames=")?;
    let reused = number_after(trace, "Task spawn: id=4 executable=0 ", "reused=")?;
    if cancelled == 0 || reused < cancelled {
        return Err(format!("tenant C reused {reused} of {cancelled} reclaimed frames").into());
    }
    verify_frames(trace)
}

/// The frame of a supervised task's capability table, charged to its domain
/// beside its address space (ADR 0100).
const TABLE: u64 = 1;

/// The heap directory and leaf that map tenant C's 3 heap pages, charged
/// beside them (ADR 0106).
const HEAP_TABLES: u64 = 2;

/// The record page of a shared buffer, charged to its creator's domain
/// beside the buffer's pages (ADR 0101).
const RECORD: u64 = 1;

/// The record page of a supervised task, charged to its domain from its
/// spawn until its parent collects it (ADR 0103). The supervisor's
/// children take paged slots, so their reclaim lines name slot 5 onwards.
const TASK_RECORD: u64 = 1;

/// Each domain is charged exactly the frames its tasks and buffers hold, and
/// teardown returns all of them (ADR 0095).
fn verify_frames(trace: &str) -> Result<()> {
    let start = reported(trace, "Domains: root holds ", " frames.")?;
    let end = reported(trace, "Domains: root holds ", " frames again.")?;
    if start == 0 || end != start {
        return Err(
            format!("the root held {start} frames at the start and {end} at the end").into(),
        );
    }
    let tenant_a = reported(trace, "Domains: tenant A holds ", " frames.")?;
    let destroyed_a = number_after(trace, "Domain destroy: id=2 domains=2 ", "frames=")?;
    let reclaimed_a = number_after(trace, "Task 5 reclaim: ", " frames=")?;
    // Tenant A also holds the record page of its subdomain A1 (ADR 0099)
    // its task's capability table (ADR 0100) and its task's record (ADR 0103).
    if reclaimed_a == 0
        || destroyed_a != tenant_a
        || reclaimed_a + 1 + TABLE + TASK_RECORD != tenant_a
    {
        return Err(format!(
            "tenant A held {tenant_a} frames, its teardown {destroyed_a} and its task {reclaimed_a}"
        )
        .into());
    }
    let destroyed_b = number_after(trace, "Domain destroy: id=3 ", "frames=")?;
    if destroyed_b != 0 {
        return Err(format!("tenant B kept {destroyed_b} frames after its task exited").into());
    }
    let tenant_c = reported(trace, "Domains: tenant C grew to ", " frames.")?;
    let destroyed_c = number_after(trace, "Domain destroy: id=2 domains=1 tasks=1 ", "frames=")?;
    // Tenant C's task reuses the first paged slot, whose reclaim line
    // names the slot, so read the last one before its cancellation.
    let (before_c, _) = trace
        .split_once("Task cancel: id=4")
        .ok_or("missing tenant C's cancellation")?;
    let reclaim_c = before_c
        .rfind("Task 5 reclaim: ")
        .ok_or("missing tenant C's reclaim")?;
    let reclaimed_c = number_after(&before_c[reclaim_c..], "Task 5 reclaim: ", " frames=")?;
    if tenant_c != reclaimed_a + 3 + HEAP_TABLES + TABLE + TASK_RECORD
        || destroyed_c != tenant_c
        || reclaimed_c + TABLE + TASK_RECORD != tenant_c
    {
        return Err(format!(
            "tenant C held {tenant_c} frames, its teardown {destroyed_c} and its task {reclaimed_c}"
        )
        .into());
    }
    let buffered = reported(
        trace,
        "Domains: a 2-page buffer raised the root to ",
        " frames.",
    )?;
    // Each buffer's record page is charged beside its pages (ADR 0101).
    let more = reported(
        trace,
        "Domains: the supervisor holds 7 buffers; their records raised the root to ",
        " frames.",
    )?;
    let (before_end, _) = trace
        .split_once("Domains: the root is permanent")
        .ok_or("missing the end of the buffer phase")?;
    let last = before_end
        .rfind("Buffer destroy: ")
        .ok_or("missing the first buffer's destruction")?;
    let returned = number_after(&before_end[last..], "Buffer destroy: ", "frames=")?;
    if buffered != start + 2 + RECORD || more != buffered + 6 * (1 + RECORD) || returned != 2 {
        return Err(format!(
            "the buffer raised the root to {buffered} of {start} frames, six more to {more}, and returned {returned}"
        )
        .into());
    }
    Ok(())
}

/// The number between `prefix` and `suffix` on the line that holds only
/// them and it.
fn reported(trace: &str, prefix: &str, suffix: &str) -> Result<u64> {
    trace
        .lines()
        .filter_map(|line| line.strip_prefix(prefix)?.strip_suffix(suffix))
        .find_map(|number| number.parse().ok())
        .ok_or_else(|| format!("missing {prefix:?}…{suffix:?}").into())
}

/// Require `lines` to appear in order, each after the previous one.
fn in_order(trace: &str, lines: &[&str]) -> Result<()> {
    let mut rest = trace;
    for line in lines {
        let (_, after) = rest
            .split_once(line)
            .ok_or_else(|| format!("missing {line:?} in order"))?;
        rest = after;
    }
    Ok(())
}

/// The decimal number after `key` on the first line that starts with
/// `prefix`.
fn number_after(trace: &str, prefix: &str, key: &str) -> Result<u64> {
    let line = trace
        .lines()
        .find(|line| line.starts_with(prefix))
        .ok_or_else(|| format!("missing {prefix:?}"))?;
    let digits: String = line
        .split_once(key)
        .ok_or_else(|| format!("missing {key:?} in {line:?}"))?
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Ok(digits.parse()?)
}

/// The same compute task, run twice, was charged about the same CPU time,
/// the root kept both runs after their tenant went, and the kernel's CPU
/// time report holds (ADR 0121).
fn verify_timed(trace: &str) -> Result<()> {
    const PREFIX: &str = "Domains: two equal compute tasks were charged ";
    let summary = trace
        .lines()
        .find_map(|line| line.trim_end().strip_prefix(PREFIX))
        .ok_or("missing the CPU time of the timed tenant")?;
    let numbers: Vec<u64> = summary
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    let [first, second, kept] = numbers[..] else {
        return Err(format!("unexpected timed tenant summary: {summary:?}").into());
    };
    let (least, most) = (first.min(second), first.max(second));
    if summary
        != format!(
            "{first} us and {second} us of CPU time; the root kept {kept} us after their tenant went."
        )
        || least == 0
        // Under TCG a host thread's preemption counts as the guest CPU's
        // time, so equal work may differ by more than the guest's own noise.
        || most > 3 * least
        || kept.abs_diff(first + second) > 1
    {
        return Err(format!("unexpected timed tenant summary: {summary:?}").into());
    }
    if !trace.lines().any(|line| {
        line.starts_with("Domains: a live busy task showed ")
            && line
                .trim_end()
                .ends_with(" us of CPU time before its tenant went.")
    }) {
        return Err("a live task's CPU time did not show".into());
    }
    let report = super::verify_cpu_time(trace)?;
    if report.retired < kept {
        return Err("the CPU time report holds less than the timed tenant used".into());
    }
    Ok(())
}

/// Pull every number out of the line that starts with `prefix`.
pub(super) fn numbers_after(trace: &str, prefix: &str) -> Result<Vec<u64>> {
    let line = trace
        .lines()
        .rev()
        .find_map(|line| line.trim_end().strip_prefix(prefix))
        .ok_or_else(|| format!("missing {prefix:?}"))?;
    Ok(line
        .split(|character: char| !character.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?)
}

/// A tenant limited to 20 ms of CPU time per 100 ms period ran work worth
/// several periods' limits within its limit per period, plus a tick or
/// slice per task and period; and the kernel throttled tasks (ADR 0122).
fn verify_limited(trace: &str) -> Result<()> {
    const PERIOD: u64 = nova_abi::time::CPU_PERIOD_US;
    const LIMIT: u64 = 20_000;
    let numbers = numbers_after(trace, "Domains: a tenant limited to ")?;
    let [20, 100, used, elapsed] = numbers[..] else {
        return Err(format!("unexpected CPU limit summary: {numbers:?}").into());
    };
    let periods = elapsed / PERIOD + 1;
    // The burn tasks need several periods' limits of CPU time.
    if used < 3 * LIMIT || used > periods * (LIMIT + 2 * 10_000) {
        return Err(
            format!("the limited tenant used {used} us of CPU time in {elapsed} us").into(),
        );
    }
    let numbers = numbers_after(trace, "CPU limits: ")?;
    let [rolled, 100, throttled, _] = numbers[..] else {
        return Err(format!("unexpected CPU limits report: {numbers:?}").into());
    };
    if rolled < 10 || throttled == 0 {
        return Err(format!("{rolled} periods rolled and {throttled} throttles").into());
    }
    Ok(())
}

#[test]
fn limited_tenant_window_includes_two_slice_tolerance() {
    let check = |used, elapsed, throttles| {
        verify_limited(&format!(
            "Domains: a tenant limited to 20 ms per 100 ms used {used} us in {elapsed} us\nCPU limits: 10 periods of 100 ms rolled, tasks throttled {throttles} times and promoted 0 times"
        ))
    };
    check(80_000, 100_000, 1).unwrap();
    assert!(check(80_001, 100_000, 1).is_err());
    assert!(check(80_000, 99_999, 1).is_err());
    assert!(check(80_000, 100_000, 0).is_err());
    assert!(check(59_999, 100_000, 1).is_err());
}

fn wakes_dominate(wakes: u64, ticks: u64, quota_wakes: u64, quota_ticks: u64) -> bool {
    match (
        wakes.checked_sub(quota_wakes),
        ticks.checked_sub(quota_ticks),
    ) {
        (Some(ap), Some(pit)) => ap >= 2 && ap > pit,
        _ => false,
    }
}
#[test]
fn idle_classification_requires_real_loan_wakes() {
    assert!(wakes_dominate(44, 88, 0, 70));
    assert!(!wakes_dominate(44, 88, 10, 54));
    assert!(!wakes_dominate(44, 88, 43, 88));
    assert!(!wakes_dominate(44, 88, 0, 89));
    assert!(!wakes_dominate(44, 88, 45, 87));
}
