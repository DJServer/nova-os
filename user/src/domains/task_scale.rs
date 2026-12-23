use super::*;

const PER_TENANT: u64 = 20;
const TOTAL: u64 = TENANTS as u64 * PER_TENANT;

pub(super) fn worker(reply: &str, park: &str, index: &str) -> Result<(), &'static str> {
    let reply = reply.parse().map_err(|_| "reply handle")?;
    let park = park.parse().map_err(|_| "park handle")?;
    let index = index.parse().map_err(|_| "worker index")?;
    loop {
        match domain::send(reply, index) {
            Ok(()) => break,
            Err(TASK_BUSY | TASK_DENIED) => domain::yield_now(),
            Err(_) => return Err("announce worker"),
        }
    }
    // Only the supervisor can send to this mailbox. Teardown cancels waiters.
    loop {
        #[cfg(feature = "wait-queue")]
        let request = domain::wait_queued(park);
        #[cfg(not(feature = "wait-queue"))]
        let request = domain::wait_receive(park);
        match request {
            #[cfg(any(feature = "wait-control", feature = "wait-queue"))]
            Err(TASK_NOT_FOUND) => {
                loop {
                    match domain::send(reply, index) {
                        Ok(()) => break,
                        Err(TASK_BUSY) => domain::yield_now(),
                        Err(_) => return Err("close notification"),
                    }
                }
                loop {
                    domain::yield_now();
                }
            }
            Err(TASK_BUSY) if cfg!(feature = "wait-queue") => {
                return Err("queued receiver was rejected");
            }
            Err(TASK_BUSY | TASK_EMPTY) => domain::yield_now(),
            Ok(token) => {
                #[cfg(feature = "mixed-dispatch")]
                if matches!(token, 4300 | 4301 | 4320 | 4321) {
                    for _ in 0..128 {
                        busy_for(if token >= 4320 { 1_000_000 } else { 250_000 })?;
                        domain::yield_now();
                    }
                }
                #[cfg(feature = "mixed-dispatch")]
                if (4200..4208).contains(&token) {
                    // Clock requires BSP service even when the only worker
                    // was woken on an AP. Echo the request only after yield.
                    expect(domain::clock(), "single worker clock")?;
                    domain::yield_now();
                }
                #[cfg(feature = "mixed-dispatch")]
                if token == 4311 {
                    expect(domain::send(reply, token), "pressure ready")?;
                    loop {
                        core::hint::spin_loop();
                    }
                }
                #[cfg(feature = "mixed-dispatch")]
                if token == 4178 {
                    expect(domain::send(reply, token), "companion ready")?;
                    // Stay runnable on an AP until normal teardown cancels us.
                    loop {
                        domain::yield_now();
                    }
                }
                #[cfg(feature = "mixed-dispatch")]
                if token == 4180 {
                    for _ in 0..96 {
                        busy_for(1_000_000)?;
                        domain::yield_now();
                    }
                    loop {
                        match domain::send(reply, 5100 + index) {
                            Ok(()) => break,
                            Err(TASK_BUSY) => domain::yield_now(),
                            Err(_) => return Err("timer reply"),
                        }
                    }
                    continue;
                }
                #[cfg(feature = "mixed-dispatch")]
                if token == 4179 {
                    for _ in 0..256 {
                        expect(domain::clock(), "contended clock")?;
                        domain::yield_now();
                    }
                    loop {
                        match domain::send(reply, 5000 + index) {
                            Ok(()) => break,
                            Err(TASK_BUSY) => domain::yield_now(),
                            Err(_) => return Err("contended reply"),
                        }
                    }
                    // A completed worker cannot consume the other request.
                    loop {
                        domain::yield_now();
                    }
                }
                #[cfg(feature = "mixed-dispatch")]
                if token == 4177 {
                    for _ in 0..64 {
                        expect(domain::clock(), "worker clock")?;
                        domain::yield_now();
                    }
                    let start = expect(domain::clock(), "timer start")?;
                    while expect(domain::clock(), "timer clock")? - start < 2_000_000_000 {
                        let burst = expect(domain::clock(), "burst")?;
                        while expect(domain::clock(), "burst clock")? - burst < 2_000_000 {
                            core::hint::spin_loop();
                        }
                        domain::yield_now();
                    }
                }
                expect(domain::send(reply, token), "peak reply")?;
            }
            _ => return Err("unexpected wakeup"),
        }
    }
}

pub(super) fn run() -> Result<(), &'static str> {
    let start = memory(ROOT, "initial memory")?;
    exercise_tables()?;
    if memory(ROOT, "after table exercise")? != start {
        return Err("table exercise leaked frames");
    }
    let pool = expect(domain::create(ROOT), "grant pool")?.0;
    expect(domain::configure(pool, 0, 1), "limit grant pool")?;
    let shared = expect(domain::create_mailbox(pool), "shared mailbox")?;
    let buffer = expect(domain::create_buffer(1), "shared buffer")?;
    let mut slots = [0; TENANTS];
    let mut identities = [[0u64; PER_TENANT as usize]; TENANTS];
    let mut handles = [(0, 0); TENANTS];
    for (tenant, slot) in slots.iter_mut().enumerate() {
        *slot = expect(domain::create(ROOT), "create tenant")?.0;
        expect(
            domain::configure_resource(Resource::Tasks, *slot, PER_TENANT, PER_TENANT),
            "reserve tasks",
        )?;
        let park = expect(domain::create_mailbox(*slot), "park mailbox")?;
        let reply = expect(domain::create_mailbox(*slot), "reply mailbox")?;
        handles[tenant] = (park, reply);
        // Force identity gaps and slot reuse while previous tenants stay live.
        let retired = expect(domain::spawn(*slot, "retire"), "temporary task")?;
        if expect(domain::wait(retired), "temporary exit")? != TASK_EXITED {
            return Err("temporary task status");
        }
        for index in 0..PER_TENANT {
            let mut line = Line {
                bytes: [0; 64],
                length: 0,
            };
            write!(line, "ready {reply} {park} {index}").map_err(|_| "worker arguments")?;
            let id = expect(domain::spawn(*slot, line.as_str()), "spawn worker")?;
            if tenant == 0 && index == 16 {
                let before = charged(Resource::Grants, ROOT, "before refusal")?;
                refused(
                    domain::grant_mailbox(shared, id, MAILBOX_SEND),
                    TASK_OVER_LIMIT,
                    "overflow should require a frame",
                )?;
                if memory(pool, "pool after refusal")?.total != 1
                    || charged(Resource::Grants, ROOT, "after refusal")? != before
                {
                    return Err("failed grant changed charges");
                }
                expect(domain::configure(pool, 0, 64), "expand grant pool")?;
            }
            expect(
                domain::grant_mailbox(shared, id, MAILBOX_SEND),
                "shared grant",
            )?;
            if index == 0 {
                expect(domain::grant_buffer(id, buffer), "sparse buffer grant")?;
            }
            identities[tenant][index as usize] = id;
            expect(
                domain::grant_mailbox(park, id, MAILBOX_RECEIVE),
                "grant park",
            )?;
            expect(
                domain::grant_mailbox(reply, id, MAILBOX_SEND),
                "grant reply",
            )?;
        }
        let mut seen = 0u64;
        for _ in 0..PER_TENANT {
            let index = wait_value(reply)?;
            if index >= PER_TENANT || seen & (1 << index) != 0 {
                return Err("invalid readiness");
            }
            seen |= 1 << index;
        }
        refused(
            domain::spawn(*slot, "spin"),
            TASK_OVER_LIMIT,
            "tenant exceeded capacity",
        )?;
        if charged(Resource::Tasks, *slot, "tenant tasks")? != PER_TENANT {
            return Err("tenant task count");
        }
    }
    let peak = charged(Resource::Tasks, ROOT, "live tasks")?;
    let grants = charged(Resource::Grants, ROOT, "live grants")?;
    if peak != TOTAL + 1 || grants != TOTAL * 3 + TENANTS as u64 {
        return Err("live object totals");
    }
    let _ = writeln!(
        Console,
        "Scale: {peak} tasks including supervisor, {grants} grants."
    );
    if memory(pool, "live leaf charges")?.total <= 1 {
        return Err("missing leaf charges");
    }
    refused(
        domain::grant_mailbox(shared, identities[TENANTS - 1][0], MAILBOX_SEND),
        TASK_BUSY,
        "duplicate overflow grant",
    )?;
    expect(domain::destroy_buffer(buffer), "drain buffer")?;
    expect(domain::destroy_mailbox(shared), "drain shared mailbox")?;
    if memory(pool, "empty pool")?.total != 0 {
        return Err("grant pages leaked");
    }
    expect(domain::destroy(pool), "release grant pool")?;
    if charged(Resource::Grants, ROOT, "drained grants")? != TOTAL * 2 {
        return Err("shared grant leak");
    }
    // Change live scheduling policy while all workers are still present.
    // The subsequent round trip tests progress after both reclassifications.
    for weight in [DEFAULT_CPU_WEIGHT * 2, DEFAULT_CPU_WEIGHT] {
        expect(domain::cpu_weight(slots[0], weight), "set live weight")?;
        if expect(domain::cpu_weight(slots[0], 0), "read live weight")? != weight {
            return Err("stale live weight");
        }
    }
    #[cfg(any(feature = "wait-control", feature = "wait-queue"))]
    measure_waiters(&slots)?;
    let start_time = expect(domain::clock(), "peak clock")?;
    for (i, (park, _)) in handles.iter().copied().enumerate() {
        expect(domain::send(park, 1000 + i as u64), "peak request")?;
    }
    for (i, (_, reply)) in handles.iter().copied().enumerate() {
        if wait_value(reply)? != 1000 + i as u64 {
            return Err("wrong tenant reply");
        }
    }
    let elapsed = expect(domain::clock(), "peak clock")? - start_time;
    let _ = writeln!(Console, "Scale: {TENANTS} peak replies in {elapsed} ns.");
    #[cfg(feature = "mixed-dispatch")]
    {
        sibling_progress(&handles, &slots, "sibling", false)?;
        sibling_progress(&handles, &slots, "timed", true)?;
        ap_pressure(&handles, &slots)?;
        timer_pressure(&handles, &slots)?;
    }
    #[cfg(any(feature = "wait-control", feature = "wait-queue"))]
    {
        let (park, reply) = handles[0];
        expect(domain::destroy_mailbox(park), "close receiver group")?;
        let mut seen = 0u64;
        for _ in 0..PER_TENANT {
            let index = wait_value(reply)?;
            if index >= PER_TENANT || seen & (1 << index) != 0 {
                return Err("duplicate or invalid close notification");
            }
            seen |= 1 << index;
        }
        writeln!(Console, "Wait close: {park} {seen}").map_err(|_| "close report")?;
    }
    let mut cancelled = 0;
    for (tenant, slot) in slots.into_iter().enumerate() {
        let result = expect(domain::destroy(slot), "destroy tenant")?;
        if result != (PER_TENANT, 1) {
            return Err("tenant teardown");
        }
        cancelled += result.0;
        for &id in &identities[tenant] {
            if expect(domain::wait(id), "reap worker")? != TASK_CANCELLED {
                return Err("worker not cancelled");
            }
        }
    }
    for (resource, count) in [
        (Resource::Tasks, 1),
        (Resource::Domains, 0),
        (Resource::Mailboxes, 0),
        (Resource::Grants, 0),
    ] {
        if charged(resource, ROOT, "remaining charges")? != count {
            return Err("remaining objects");
        }
    }
    let end = memory(ROOT, "final memory")?;
    if end != start {
        return Err("remaining frames");
    }
    let _ = writeln!(
        Console,
        "Scale: {cancelled} cancelled, {} frames restored to baseline.",
        end.total
    );
    Ok(())
}

#[cfg(any(feature = "wait-control", feature = "wait-queue"))]
fn measure_waiters(slots: &[u64]) -> Result<(), &'static str> {
    let sample = || -> Result<u64, &'static str> {
        let mut sum = 0u64;
        for &slot in slots {
            sum = sum
                .checked_add(expect(domain::time(slot), "receiver charge")?.total)
                .ok_or("receiver charge overflow")?;
        }
        Ok(sum)
    };
    let delay = || -> Result<(), &'static str> {
        let start = expect(domain::clock(), "start idle")?;
        while expect(domain::clock(), "idle clock")? - start < 200_000_000 {
            domain::yield_now();
        }
        Ok(())
    };
    delay()?;
    let start = expect(domain::clock(), "first clock")?;
    let before = sample()?;
    delay()?;
    let cpu = sample()?
        .checked_sub(before)
        .ok_or("receiver clock reversed")?;
    let elapsed = expect(domain::clock(), "last clock")? - start;
    writeln!(Console, "Wait sample: {elapsed} {cpu}").map_err(|_| "idle report")
}

const OWNERS: usize = 16;
const WINDOW: usize = nova_abi::buffers::WINDOW_PAGES;

// The supervisor cancels the parked owner with all mappings still live.
pub(super) fn fill(reply: &str, park: &str, index: &str) -> Result<(), &'static str> {
    for _ in 0..WINDOW {
        expect(domain::create_buffer(1), "fill shared window")?;
    }
    worker(reply, park, index)
}

#[cfg(any(feature = "mixed-dispatch", feature = "home-wake"))]
fn busy_for(ns: u64) -> Result<(), &'static str> {
    let start = expect(domain::clock(), "peer start")?;
    while expect(domain::clock(), "peer time")? - start < ns {
        core::hint::spin_loop();
    }
    Ok(())
}

#[cfg(feature = "mixed-dispatch")]
fn peer_timers(park: u64, reply: u64) -> Result<(), &'static str> {
    // Spend spare time on the supervisor before adding the AP companion.
    // Two ordinary peers can then outrank it together at a timer tick.
    let start = expect(domain::clock(), "timer phase start")?;
    let (mut sent, mut seen) = (0, 0u8);
    while seen != 3 {
        if sent < 2 {
            match domain::send(park, 4180) {
                Ok(()) => sent += 1,
                Err(TASK_BUSY) => {}
                Err(_) => return Err("timer request"),
            }
        }
        busy_for(2_000_000)?;
        domain::yield_now();
        match domain::receive(reply) {
            Ok(id @ 5100..=5101) if seen & (1 << (id - 5100)) == 0 => seen |= 1 << (id - 5100),
            Err(TASK_EMPTY | TASK_BUSY) => {}
            _ => return Err("wrong timer worker"),
        }
        if expect(domain::clock(), "timer phase clock")? - start > 10_000_000_000 {
            return Err("timer workers timeout");
        }
    }
    Ok(())
}

fn buffer_peak(limit: u64) -> Result<(), &'static str> {
    if limit != (OWNERS * WINDOW) as u64 {
        return Err("unexpected buffer geometry");
    }
    let pool = expect(domain::create(ROOT), "buffer pool")?.0;
    let park = expect(domain::create_mailbox(pool), "buffer park")?;
    let reply = expect(domain::create_mailbox(pool), "buffer reply")?;
    let mut ids = [0; OWNERS];
    for (index, id) in ids.iter_mut().enumerate() {
        let mut line = Line {
            bytes: [0; 64],
            length: 0,
        };
        write!(line, "fill {reply} {park} {index}").map_err(|_| "owner arguments")?;
        *id = expect(domain::spawn(pool, line.as_str()), "spawn owner")?;
        expect(
            domain::grant_mailbox(park, *id, MAILBOX_RECEIVE),
            "park owner",
        )?;
        expect(
            domain::grant_mailbox(reply, *id, MAILBOX_SEND),
            "owner reply",
        )?;
        if wait_value(reply)? != index as u64
            || charged(Resource::Buffers, pool, "owner buffers")? != ((index + 1) * WINDOW) as u64
        {
            return Err("buffer owner readiness");
        }
        #[cfg(feature = "mixed-dispatch")]
        if index == 0 {
            // No companion or sibling has been created yet. Keep the
            // supervisor runnable so a returning AP can offer directly.
            let start = expect(domain::clock(), "single worker start")?;
            for token in 4200..4208 {
                expect(domain::send(park, token), "single request")?;
                loop {
                    domain::yield_now();
                    match domain::receive(reply) {
                        Ok(value) if value == token => break,
                        Err(TASK_EMPTY | TASK_BUSY) => {}
                        _ => return Err("single worker reply out of order"),
                    }
                    if expect(domain::clock(), "single worker wait")? - start > 10_000_000_000 {
                        return Err("single worker timeout");
                    }
                }
            }
            let elapsed = expect(domain::clock(), "single worker end")? - start;
            writeln!(Console, "Scale: 8 single clock yields in {elapsed} ns.")
                .map_err(|_| "single worker report")?;
        }
        #[cfg(feature = "mixed-dispatch")]
        if index == 1 {
            peer_timers(park, reply)?;
            expect(domain::send(park, 4178), "companion")?;
            if wait_value(reply)? != 4178 {
                return Err("companion reply");
            }
            expect(domain::send(park, 4177), "mixed request")?;
            let start = expect(domain::clock(), "mixed start")?;
            loop {
                for _ in 0..16 {
                    domain::yield_now();
                }
                match domain::receive(reply) {
                    Ok(4177) => break,
                    Err(TASK_EMPTY | TASK_BUSY)
                        if expect(domain::clock(), "mixed clock")? - start < 10_000_000_000 => {}
                    _ => return Err("mixed reply"),
                }
            }
        }
        #[cfg(feature = "mixed-dispatch")]
        if index == 2 {
            // The companion keeps yielding independently. The two remaining
            // workers compete for the BSP with a fixed number of requests.
            let start = expect(domain::clock(), "contention start")?;
            let (mut sent, mut seen) = (0, 0u8);
            while seen.count_ones() != 2 {
                if sent < 2 {
                    match domain::send(park, 4179) {
                        Ok(()) => sent += 1,
                        Err(TASK_BUSY) => {}
                        Err(_) => return Err("contended request"),
                    }
                }
                domain::yield_now();
                match domain::receive(reply) {
                    Ok(id @ 5000..=5002) if seen & (1 << (id - 5000)) == 0 => {
                        seen |= 1 << (id - 5000);
                    }
                    Err(TASK_EMPTY | TASK_BUSY) => {}
                    _ => return Err("missing or duplicate worker"),
                }
                if expect(domain::clock(), "contention clock")? - start > 10_000_000_000 {
                    return Err("contended progress timeout");
                }
            }
            let elapsed = expect(domain::clock(), "contention end")? - start;
            writeln!(
                Console,
                "Scale: 512 competing clock yields in {elapsed} ns."
            )
            .map_err(|_| "contention report")?;
        }
    }
    // This caller still has its whole window free. Only global capacity can bind.
    let before = memory(ROOT, "full buffer table")?;
    refused(domain::create_buffer(1), TASK_BUSY, "buffer overflow")?;
    if charged(Resource::Buffers, ROOT, "buffer peak")? != limit
        || memory(ROOT, "after buffer overflow")? != before
    {
        return Err("buffer overflow changed charges");
    }
    if expect(domain::destroy(pool), "destroy buffer pool")? != (OWNERS as u64, 1) {
        return Err("buffer pool teardown");
    }
    for id in ids {
        if expect(domain::wait(id), "reap owner")? != TASK_CANCELLED {
            return Err("owner not cancelled");
        }
    }
    if charged(Resource::Buffers, ROOT, "cancelled buffers")? != 0 {
        return Err("cancelled buffer leak");
    }
    writeln!(
        Console,
        "Buffers: {limit} live across {OWNERS} owners, overflow refused, all reclaimed."
    )
    .map_err(|_| "report buffer peak")
}

// Keep this frame separate from the worker identity array.
#[inline(never)]
fn exercise_tables() -> Result<(), &'static str> {
    let limit = |r| expect(domain::quotas_of(r, ROOT), "object quota").map(|q| q.limit);
    let tasks = limit(Resource::Tasks)?;
    let domains = limit(Resource::Domains)?;
    let boxes = limit(Resource::Mailboxes)?;
    let buffers = limit(Resource::Buffers)?;
    if tasks < TOTAL + 1 || domains <= 1022 || boxes <= 512 || buffers != boxes {
        return Err("object budget did not grow");
    }
    let parent = expect(domain::create(ROOT), "table parent")?.0;
    for _ in 1..domains {
        let (cap, _) = expect(domain::create(parent), "grow domain table")?;
        expect(domain::release(cap), "drop child capability")?;
    }
    refused(domain::create(parent), TASK_BUSY, "exceed domain capacity")?;
    if charged(Resource::Domains, ROOT, "domain peak")? != domains {
        return Err("domain peak");
    }
    let first = expect(domain::create_mailbox(parent), "first mailbox")?;
    let mut last = first;
    for _ in 1..boxes {
        last = expect(domain::create_mailbox(parent), "grow mailbox table")?;
    }
    refused(
        domain::create_mailbox(parent),
        TASK_BUSY,
        "exceed mailbox capacity",
    )?;
    expect(domain::destroy_mailbox(first), "remove first mailbox")?;
    let replacement = expect(domain::create_mailbox(parent), "reuse mailbox slot")?;
    refused(
        domain::send(first, 7),
        TASK_NOT_FOUND,
        "retired mailbox handle",
    )?;
    for handle in [last, replacement] {
        expect(domain::send(handle, handle), "send after index move")?;
        if wait_value(handle)? != handle {
            return Err("mailbox value after index move");
        }
    }
    if charged(Resource::Mailboxes, ROOT, "mailbox peak")? != boxes {
        return Err("mailbox peak");
    }
    if expect(domain::destroy(parent), "destroy table tree")? != (0, domains) {
        return Err("table teardown");
    }
    if charged(Resource::Domains, ROOT, "domains after drain")? != 0
        || charged(Resource::Mailboxes, ROOT, "boxes after drain")? != 0
    {
        return Err("table charges remain");
    }
    buffer_peak(buffers)?;
    let mut addresses = [0; nova_abi::buffers::WINDOW_PAGES];
    for address in &mut addresses {
        *address = expect(domain::create_buffer(1), "grow buffer table")?;
    }
    expect(domain::destroy_buffer(addresses[0]), "drop buffer anchor")?;
    addresses[0] = expect(domain::create_buffer(1), "reuse buffer slot")?;
    for address in addresses {
        expect(domain::destroy_buffer(address), "drain buffer table")?;
    }
    if charged(Resource::Buffers, ROOT, "buffers after drain")? != 0 {
        return Err("buffer charges remain");
    }
    writeln!(
        Console,
        "Tables: {tasks} task slots, {domains} domains, {boxes} mailboxes, {buffers} buffer slots."
    )
    .map_err(|_| "report table limits")
}

#[cfg(feature = "mixed-dispatch")]
fn sibling_progress(
    handles: &[(u64, u64)],
    slots: &[u64],
    phase: &str,
    timed: bool,
) -> Result<(), &'static str> {
    let base = if timed { 4320 } else { 4300 };
    let mut before = [0; 2];
    for (i, baseline) in before.iter_mut().enumerate() {
        *baseline = expect(domain::time(slots[i]), "initial sibling CPU")?.total;
    }
    let start = expect(domain::clock(), "start siblings")?;
    for (i, &(park, _)) in handles[..2].iter().enumerate() {
        expect(domain::send(park, base + i as u64), "sibling request")?;
    }
    let mut done = [false; 2];
    while done != [true; 2] {
        // Keep the supervisor active long enough for a PIT interrupt
        // while workers from two different tenants await service.
        if timed {
            busy_for(2_000_000)?;
        }
        domain::yield_now();
        for (i, complete) in done.iter_mut().enumerate() {
            if !*complete {
                match domain::receive(handles[i].1) {
                    Ok(value) if value == base + i as u64 => *complete = true,
                    Err(TASK_EMPTY | TASK_BUSY) => {}
                    _ => return Err("wrong sibling reply"),
                }
            }
        }
        if expect(domain::clock(), "sibling progress")? - start > 10_000_000_000 {
            return Err("sibling stalled");
        }
    }
    let elapsed = expect(domain::clock(), "finish siblings")? - start;
    let mut used = [0; 2];
    for (i, charge) in used.iter_mut().enumerate() {
        *charge = expect(domain::time(slots[i]), "final sibling CPU")?
            .total
            .checked_sub(before[i])
            .filter(|&n| n > 0)
            .ok_or("missing sibling charge")?;
    }
    writeln!(
        Console,
        "Scale: {phase} progress {elapsed} {} {}",
        used[0], used[1]
    )
    .map_err(|_| "sibling report")
}

// Keep the original weighted phase intact. Its spinners must return to
// shared selection on a timer. Give local queues independent CPU-bound
// work as well, without changing any weight or forcing a placement.
#[cfg(feature = "mixed-dispatch")]
fn timer_pressure(handles: &[(u64, u64)], slots: &[u64]) -> Result<(), &'static str> {
    for &(park, reply) in &handles[14..22] {
        expect(domain::send(park, 4311), "ordinary spinner request")?;
        if wait_value(reply)? != 4311 {
            return Err("missing ordinary spinner");
        }
    }
    let mut before = [0; 20];
    for (sample, &slot) in before.iter_mut().zip(&slots[2..22]) {
        *sample = expect(domain::time(slot), "timer baseline")?.total;
    }
    // Keep the supervisor runnable alongside both classes. This interval
    // is independent of the kernel counters and never retries on a miss.
    busy_for(1_000_000_000)?;
    let mut minimum = [u64::MAX; 2];
    let mut charges = [0u64; 20];
    for (i, (&start, &slot)) in before.iter().zip(&slots[2..22]).enumerate() {
        let delta = expect(domain::time(slot), "timer sample")?
            .total
            .checked_sub(start)
            .filter(|&n| n > 0)
            .ok_or("stalled timer tenant")?;
        charges[i] = delta;
        let class = usize::from(i >= 12);
        minimum[class] = minimum[class].min(delta);
    }
    for (i, ns) in charges.into_iter().enumerate() {
        writeln!(Console, "Timer tenant {} CPU {ns}", i + 2).map_err(|_| "tenant charge")?;
    }
    writeln!(
        Console,
        "Scale: timer CPU minima {} {}",
        minimum[0], minimum[1]
    )
    .map_err(|_| "timer charge report")
}

#[cfg(feature = "mixed-dispatch")]
fn ap_pressure(handles: &[(u64, u64)], slots: &[u64]) -> Result<(), &'static str> {
    // Each independent tenant leaves one runnable worker behind.
    // Normal domain teardown must cancel them all and reconcile charges.
    // The spinners never yield. Other workers of these same weighted
    // tenants can join a local queue after a cooperative yield.
    for (i, &slot) in slots[2..14].iter().enumerate() {
        let weight = DEFAULT_CPU_WEIGHT + 1 + i as u64;
        if expect(domain::cpu_weight(slot, weight), "pressure weight")? != weight {
            return Err("stale pressure weight");
        }
    }
    for &(park, reply) in &handles[2..14] {
        expect(domain::send(park, 4311), "pressure request")?;
        if wait_value(reply)? != 4311 {
            return Err("missing pressure worker");
        }
    }
    let mut samples = [0; 12];
    for (sample, &domain) in samples.iter_mut().zip(&slots[2..14]) {
        *sample = expect(domain::time(domain), "initial pressure CPU")?.total;
    }
    sibling_progress(handles, slots, "pressure", false)?;
    let mut least = u64::MAX;
    for (sample, &domain) in samples.iter().zip(&slots[2..14]) {
        let now = expect(domain::time(domain), "final pressure CPU")?.total;
        least = least.min(
            now.checked_sub(*sample)
                .filter(|&n| n > 0)
                .ok_or("stalled pressure tenant")?,
        );
    }
    writeln!(Console, "Scale: minimum pressure CPU {least} ns.").map_err(|_| "pressure report")
}

#[cfg(feature = "home-wake")]
pub(super) fn home_wake() -> Result<(), &'static str> {
    let initial = memory(ROOT, "initial memory")?;
    let receiver = expect(domain::create(ROOT), "receiver domain")?.0;
    let peer = expect(domain::create(ROOT), "peer domain")?.0;
    let park = expect(domain::create_mailbox(receiver), "requests")?;
    let reply = expect(domain::create_mailbox(receiver), "replies")?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "ready {reply} {park} 0").map_err(|_| "arguments")?;
    let worker = expect(domain::spawn(receiver, line.as_str()), "receiver")?;
    expect(
        domain::grant_mailbox(park, worker, MAILBOX_RECEIVE),
        "receive right",
    )?;
    expect(
        domain::grant_mailbox(reply, worker, MAILBOX_SEND),
        "reply right",
    )?;
    if wait_value(reply)? != 0 {
        return Err("receiver readiness");
    }
    let spinner = expect(domain::spawn(peer, "spin"), "independent peer")?;
    let start = expect(domain::time(peer), "initial peer time")?.total;
    for token in 1..=128 {
        // Space independent requests so that the receiver can park again.
        // Whether it actually parked is measured by the kernel.
        busy_for(1_000_000)?;
        expect(domain::send(park, token), "request")?;
        if wait_value(reply)? != token {
            return Err("incorrect reply");
        }
    }
    if expect(domain::time(peer), "peer time")?.total <= start {
        return Err("peer stalled");
    }
    for (slot, task) in [(receiver, worker), (peer, spinner)] {
        if expect(domain::destroy(slot), "destroy")? != (1, 1)
            || expect(domain::wait(task), "reap")? != TASK_CANCELLED
        {
            return Err("wake teardown");
        }
    }
    if memory(ROOT, "remaining memory")? != initial
        || charged(Resource::Tasks, ROOT, "remaining tasks")? != 1
        || charged(Resource::Mailboxes, ROOT, "remaining mailboxes")? != 0
        || charged(Resource::Grants, ROOT, "remaining grants")? != 0
    {
        return Err("wake resource leak");
    }
    writeln!(
        Console,
        "Home wake: 128 replies, peer progressed, baseline restored."
    )
    .map_err(|_| "report")
}
