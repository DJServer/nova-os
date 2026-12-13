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
                    "SAMPLE {load} {trial} {} {elapsed} {cpu} {ios} {ROUNDS} {} {} {} {}",
                    u8::from(measured),
                    samples[511],
                    samples[972],
                    samples[1013],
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
