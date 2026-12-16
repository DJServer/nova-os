//! Paired guest samples for the benchmark image only (ADR 0136).
use super::*;

const ROUNDS: usize = 1024;

pub(super) fn relay(input: &str, output: &str) -> Result<(), &'static str> {
    let input = input.parse().map_err(|_| "input")?;
    let output = output.parse().map_err(|_| "output")?;
    loop {
        match domain::wait_receive(input) {
            Ok(value) => expect(domain::send(output, value + 1), "reply")?,
            Err(TASK_EMPTY | TASK_DENIED) => domain::yield_now(),
            _ => return Err("receive"),
        }
    }
}

pub(super) fn storage() -> Result<(), &'static str> {
    let path = "/data/stream";
    loop {
        match vfs::create_file(path) {
            Ok(()) | Err(vfs::Error::Exists) => {}
            Err(_) => return Err("create"),
        }
        {
            let mut file = vfs_expect(Handle::open(path, vfs::WRITE), "open")?;
            if vfs_expect(file.write(&[7; 4096]), "write")? != 4096 {
                return Err("short write");
            }
        }
        vfs_expect(vfs::remove(path), "unlink")?;
    }
}

fn clock() -> Result<u64, &'static str> {
    expect(domain::clock(), "clock")
}

fn exchange(request: u64, reply: u64, value: u64) -> Result<(), &'static str> {
    expect(domain::send(request, value), "request")?;
    if wait_value(reply)? != value + 1 {
        return Err("sequence");
    }
    Ok(())
}

pub(super) fn run() -> Result<(), &'static str> {
    #[cfg(feature = "storage-progress")]
    if cfg!(feature = "storage-progress") {
        return progress();
    }
    let (victim, _) = expect(domain::create(ROOT), "victim")?;
    let request = expect(domain::create_mailbox(victim), "request mailbox")?;
    let reply = expect(domain::create_mailbox(victim), "reply mailbox")?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "latency {request} {reply}").map_err(|_| "format")?;
    let server = expect(domain::spawn(victim, line.as_str()), "relay")?;
    expect(
        domain::grant_mailbox(reply, server, MAILBOX_SEND),
        "send right",
    )?;
    expect(
        domain::grant_mailbox(request, server, MAILBOX_RECEIVE),
        "receive right",
    )?;
    for load in ["idle", "cpu", "storage"] {
        let (neighbor, _) = expect(domain::create(ROOT), "neighbor")?;
        let child = match load {
            "idle" => None,
            "cpu" => Some(expect(domain::spawn(neighbor, "busy"), "cpu")?),
            _ => {
                expect(
                    domain::namespace(neighbor, "/data/tenants/bench", 450),
                    "namespace",
                )?;
                Some(expect(domain::spawn(neighbor, "storage"), "storage")?)
            }
        };
        for trial in 0..3 {
            for measured in [trial % 2 == 1, trial % 2 == 0] {
                for i in 0..32 {
                    exchange(request, reply, i)?;
                }
                let mut samples = [0; ROUNDS];
                let before = expect(domain::time(neighbor), "time")?.total;
                let requests = io_totals(neighbor)?.0;
                if measured {
                    expect(domain::profile(true), "begin profile")?;
                }
                let start = clock()?;
                for (i, sample) in samples.iter_mut().enumerate() {
                    if i % 16 == 0 {
                        domain::yield_now();
                    }
                    let t = clock()?;
                    exchange(request, reply, i as u64)?;
                    *sample = clock()?.checked_sub(t).ok_or("backwards clock")?;
                }
                let elapsed = clock()?.checked_sub(start).ok_or("clock")?;
                let cpu = expect(domain::time(neighbor), "time")?.total - before;
                let ios = io_totals(neighbor)?.0 - requests;
                if measured {
                    expect(domain::profile(false), "end profile")?;
                }
                samples.sort_unstable();
                writeln!(
                    Console,
                    "SAMPLE {load} {trial} {} {elapsed} {cpu} {ios} {ROUNDS} {} {} {} {} {}",
                    u8::from(measured),
                    samples[511],
                    samples[972],
                    samples[1013],
                    samples[1022],
                    samples[1023]
                )
                .map_err(|_| "sample")?;
            }
        }
        expect(domain::destroy(neighbor), "destroy neighbor")?;
        if let Some(id) = child
            && expect(domain::wait(id), "wait")? != TASK_CANCELLED
        {
            return Err("neighbor quit");
        }
    }
    expect(domain::destroy(victim), "destroy relay")?;
    expect(domain::wait(server), "collect relay")?;
    Ok(())
}

#[cfg(feature = "storage-progress")]
pub(super) fn pulse(slot: &str) -> Result<(), &'static str> {
    let handle = slot.parse().map_err(|_| "mailbox")?;
    loop {
        match domain::send(handle, 37) {
            Err(TASK_DENIED) => {
                domain::yield_now();
                continue;
            }
            Ok(()) => {}
            _ => return Err("pulse send"),
        }
        if domain::receive(handle) != Ok(37) {
            return Err("pulse receive");
        }
    }
}

#[cfg(feature = "storage-progress")]
pub(super) fn drain() -> Result<(), &'static str> {
    let path = "/data/large";
    vfs_expect(vfs::create_file(path), "create large")?;
    {
        let mut f = vfs_expect(Handle::open(path, vfs::WRITE), "open large")?;
        for _ in 0..32 {
            if f.write(&[1; 4096]) != Ok(4096) {
                return Err("extend large");
            }
        }
    }
    if vfs::remove(path).is_ok() {
        return Err("missing timeout");
    }
    if vfs::create_file("/data/failed").is_ok() {
        return Err("device not stopped");
    }
    Ok(())
}

#[cfg(feature = "storage-progress")]
pub(super) fn recover() -> Result<(), &'static str> {
    if !matches!(
        Handle::open("/data/large", vfs::READ),
        Err(vfs::Error::NotFound)
    ) {
        return Err("stale file");
    }
    vfs_expect(vfs::create_file("/data/recovered"), "recovery")
}

#[cfg(feature = "storage-progress")]
fn progress() -> Result<(), &'static str> {
    let (ipc, _) = expect(domain::create(ROOT), "ipc")?;
    let (io, _) = expect(domain::create(ROOT), "storage")?;
    expect(
        domain::namespace(io, "/data/tenants/drain", 481),
        "namespace",
    )?;
    let used = expect(domain::disk_usage(io, DISK_BLOCKS), "before")?.0;
    let handle = expect(domain::create_mailbox(ipc), "mailbox")?;
    let mut line = Line {
        bytes: [0; 64],
        length: 0,
    };
    write!(line, "pulse {handle}").map_err(|_| "line")?;
    let peer = expect(domain::spawn(ipc, line.as_str()), "peer")?;
    expect(
        domain::grant_mailbox(handle, peer, MAILBOX_SEND | MAILBOX_RECEIVE),
        "grant",
    )?;
    let phase = if used == 0 {
        expect(domain::progress(2), "arm")?;
        "drain"
    } else {
        "recover"
    };
    run_task(io, phase)?;
    let timeout = expect(domain::progress(3), "timeout")?;
    let delete = expect(domain::progress(4), "delete")?;
    let service = expect(domain::progress(5), "service")?;
    writeln!(
        Console,
        "Progress {phase} before={used} timeout={timeout} delete={delete} service={service}"
    )
    .map_err(|_| "log")?;
    if service == 0
        || (used == 0 && (timeout == 0 || delete < timeout))
        || (used != 0 && expect(domain::disk_usage(io, DISK_BLOCKS), "after")?.0 != 0)
    {
        return Err("progress");
    }
    expect(domain::destroy(ipc), "cancel")?;
    if expect(domain::wait(peer), "collect")? != TASK_CANCELLED {
        return Err("peer stopped");
    }
    expect(domain::destroy(io), "storage teardown")?;
    if used != 0 {
        cancellation()?;
    }
    Ok(())
}

#[cfg(feature = "storage-progress")]
pub(super) fn cancel_writer() -> Result<(), &'static str> {
    vfs_expect(vfs::create_file("/data/token"), "cancel file")?;
    let mut file = vfs_expect(Handle::open("/data/token", vfs::WRITE), "cancel handle")?;
    loop {
        vfs_expect(file.seek(0), "cancel seek")?;
        vfs_expect(file.write(&[42]), "cancel write")?;
    }
}

#[cfg(feature = "storage-progress")]
fn cancellation() -> Result<(), &'static str> {
    let (old, id) = expect(domain::create(ROOT), "first generation")?;
    expect(
        domain::namespace(old, "/data/tenants/cancel", 482),
        "cancel namespace",
    )?;
    expect(domain::io(old, IO_REQUESTS, 0, 1), "cancel limit")?;
    let initial = expect(domain::progress(6), "waits")?;
    let writer = expect(domain::spawn(old, "cancel-io"), "cancel writer")?;
    let start = clock()?;
    while expect(domain::progress(6), "poll waits")? == initial {
        if clock()?.saturating_sub(start) > 2_000_000_000 {
            return Err("no throttled request");
        }
        domain::yield_now();
    }
    expect(domain::destroy(old), "cancel pending request")?;
    if expect(domain::wait(writer), "collect writer")? != TASK_CANCELLED {
        return Err("writer survived");
    }
    // A capability slot number can be reassigned to the manager by create.
    // Check revocation before granting any new authority.
    if !matches!(domain::query(old), Err(TASK_NOT_FOUND)) {
        return Err("revoked capability");
    }
    let (new, reused) = expect(domain::create(ROOT), "replacement")?;
    if id != reused {
        return Err("generation");
    }
    expect(
        domain::namespace(new, "/data/tenants/new", 483),
        "replacement namespace",
    )?;
    let start = clock()?;
    while clock()?.saturating_sub(start) < 220_000_000 {
        domain::yield_now();
    }
    if io_totals(new)? != (0, 0) || expect(domain::query(new), "replacement tasks")?.tasks != 0 {
        return Err("late completion");
    }
    expect(domain::destroy(new), "destroy replacement")?;
    writeln!(
        Console,
        "Cancelled I/O: reused domain {id}, no late charge."
    )
    .map_err(|_| "console")
}
