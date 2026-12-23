//! Equal work on any CPU count. Sixteen workers in separate domains either
//! compute alone or exchange messages in pairs. Every worker sleeps on its
//! own mailbox between rounds, so no polling enters the measurement.
use super::*;

const WORKERS: usize = 16;
const ROUNDS: usize = 7;
const STEPS: u64 = 6_000_000;
const EXCHANGES: u64 = 128;
const COMPUTE: u64 = 1;
const EXCHANGE: u64 = 2;

fn mix(mut state: u64) -> u64 {
    for _ in 0..STEPS {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
    }
    core::hint::black_box(state)
}

pub(super) fn worker(ports: [&str; 5]) -> Result<(), &'static str> {
    let mut numbers = [0; 5];
    for (number, port) in numbers.iter_mut().zip(ports) {
        *number = port.parse().map_err(|_| "worker argument")?;
    }
    let [go, done, ball, peer, index] = numbers;
    loop {
        let value = match domain::wait_receive(go) {
            Ok(COMPUTE) => mix(index + 1),
            Ok(EXCHANGE) => {
                for n in 0..EXCHANGES {
                    if index % 2 == 0 {
                        expect(domain::send(peer, n), "serve")?;
                    }
                    if wait_value(ball)? != n {
                        return Err("wrong exchange value");
                    }
                    if index % 2 == 1 {
                        expect(domain::send(peer, n), "return")?;
                    }
                }
                EXCHANGES
            }
            // The supervisor grants the mailboxes after the spawn.
            Err(TASK_DENIED) => {
                domain::yield_now();
                continue;
            }
            _ => return Err("worker request"),
        };
        expect(domain::send(done, value), "worker result")?;
    }
}

fn retire(slot: u64, id: u64) -> Result<(), &'static str> {
    if expect(domain::destroy(slot), "destroy domain")? != (1, 1)
        || expect(domain::wait(id), "reap worker")? != TASK_CANCELLED
    {
        return Err("worker teardown");
    }
    Ok(())
}

pub(super) fn run() -> Result<(), &'static str> {
    let mut slots = [0; WORKERS];
    // Request, result and exchange mailboxes of each worker.
    let mut ports = [[0; 3]; WORKERS];
    for (slot, ports) in slots.iter_mut().zip(&mut ports) {
        *slot = expect(domain::create(ROOT), "create domain")?.0;
        for port in ports {
            *port = expect(domain::create_mailbox(*slot), "create mailbox")?;
        }
    }
    let mut ids = [0; WORKERS];
    for index in 0..WORKERS {
        let [go, done, ball] = ports[index];
        let peer = ports[index ^ 1][2];
        let mut line = Line {
            bytes: [0; 64],
            length: 0,
        };
        write!(line, "fixed {go} {done} {ball} {peer} {index}").map_err(|_| "arguments")?;
        let id = expect(domain::spawn(slots[index], line.as_str()), "spawn")?;
        ids[index] = id;
        // `go` comes last: it admits the worker to its first request.
        for (port, rights) in [
            (done, MAILBOX_SEND),
            (ball, MAILBOX_RECEIVE),
            (peer, MAILBOX_SEND),
            (go, MAILBOX_RECEIVE),
        ] {
            expect(domain::grant_mailbox(port, id, rights), "grant")?;
        }
    }
    // Expected values come from the supervisor, outside the timed rounds.
    let mut sums = [0; WORKERS];
    for (sum, index) in sums.iter_mut().zip(1..) {
        *sum = mix(index);
    }
    let mut medians = [[0; 3]; 2];
    for ((kind, name), summary) in [(COMPUTE, "compute"), (EXCHANGE, "exchange")]
        .into_iter()
        .zip(&mut medians)
    {
        let mut times = [0; ROUNDS];
        for (round, time) in times.iter_mut().enumerate() {
            let start = expect(domain::clock(), "round start")?;
            for [go, ..] in ports {
                expect(domain::send(go, kind), "request")?;
            }
            for (index, [_, done, _]) in ports.into_iter().enumerate() {
                let value = wait_value(done)?;
                if value
                    != if kind == COMPUTE {
                        sums[index]
                    } else {
                        EXCHANGES
                    }
                {
                    return Err("wrong result");
                }
            }
            let elapsed = expect(domain::clock(), "round end")? - start;
            let _ = writeln!(Console, "Fixed work: {name} {round} {elapsed}");
            *time = elapsed;
        }
        // The first round also places the workers on their CPUs.
        let times = &mut times[1..];
        times.sort_unstable();
        let middle = times.len() / 2;
        *summary = [
            (times[middle - 1] + times[middle]) / 2,
            times[0],
            times[times.len() - 1],
        ];
    }
    // Destroy half of the pairs while every pair exchanges. Each destroy
    // races sends, waits and wakes of its own pair on other CPUs. The other
    // pairs must finish with every message in order.
    for [go, ..] in ports {
        expect(domain::send(go, EXCHANGE), "race request")?;
    }
    let doomed = |index: &usize| index % 4 < 2;
    for index in (0..WORKERS).filter(doomed) {
        // A worker whose peer went first may fail its next call and exit
        // before its own domain is destroyed.
        let (tasks, domains) = expect(domain::destroy(slots[index]), "destroy domain")?;
        let outcome = expect(domain::wait(ids[index]), "reap worker")?;
        if tasks > 1 || domains != 1 || (tasks == 1) != (outcome == TASK_CANCELLED) {
            return Err("raced teardown");
        }
    }
    for index in (0..WORKERS).filter(|index| !doomed(index)) {
        if wait_value(ports[index][1])? != EXCHANGES {
            return Err("a destroyed peer disturbed an unrelated pair");
        }
    }
    let _ = writeln!(Console, "Fixed work: race completed");
    for index in (0..WORKERS).filter(|index| !doomed(index)) {
        retire(slots[index], ids[index])?;
    }
    for (name, times) in ["compute", "exchange"].into_iter().zip(medians) {
        let [median, least, most] = times.map(|time| time / 1000);
        let _ = writeln!(
            Console,
            "Result: {name} median {median} us, {least} to {most}"
        );
    }
    Ok(())
}
