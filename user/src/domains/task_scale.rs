use super::*;

const PER_TENANT: u64 = 16;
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
        match domain::wait_receive(park) {
            Err(TASK_BUSY | TASK_EMPTY) => domain::yield_now(),
            Ok(token) => expect(domain::send(reply, token), "peak reply")?,
            _ => return Err("unexpected wakeup"),
        }
    }
}

pub(super) fn run() -> Result<(), &'static str> {
    let start = memory(ROOT, "initial memory")?;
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
    if peak != TOTAL + 1 || grants != TOTAL * 2 {
        return Err("live object totals");
    }
    let _ = writeln!(
        Console,
        "Scale: {peak} tasks including supervisor, {grants} grants."
    );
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
