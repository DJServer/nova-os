//! Mixed-size V2 transfers across a cold restart.
use super::*;
const FILE: &str = "/data/pattern";
const SIZES: [usize; 3] = [512, 4096, 8192];

pub(super) fn run() -> Result<(), &'static str> {
    let (slot, _) = expect(domain::create(ROOT), "cold domain")?;
    expect(
        domain::namespace(slot, "/data/tenants/cold", 481),
        "cold namespace",
    )?;
    let (other, _) = expect(domain::create(ROOT), "competitor domain")?;
    expect(
        domain::namespace(other, "/data/tenants/other", 482),
        "competitor namespace",
    )?;
    let peer = expect(domain::spawn(other, "compete"), "competitor")?;
    let id = expect(domain::spawn(slot, "cold"), "cold worker")?;
    if expect(domain::wait(id), "cold completion")? != TASK_EXITED {
        return Err("cold worker failed");
    }
    if expect(domain::wait(peer), "competitor completion")? != TASK_EXITED {
        return Err("competitor failed");
    }
    Ok(())
}

pub(super) fn exercise(peer: bool) -> Result<(), &'static str> {
    let (mut file, write, seed) = match Handle::open(FILE, vfs::READ) {
        Ok(f) if peer => {
            drop(f);
            (
                vfs_expect(Handle::open(FILE, vfs::WRITE), "peer rewrite")?,
                true,
                0x5a,
            )
        }
        Ok(f) => (f, false, 0),
        Err(vfs::Error::NotFound) => {
            vfs_expect(vfs::create_file(FILE), "cold create")?;
            (
                vfs_expect(Handle::open(FILE, vfs::WRITE), "cold open")?,
                true,
                if peer { 0xa5 } else { 0 },
            )
        }
        Err(_) => return Err("cold lookup"),
    };
    let mut block = [0u8; 8192];
    let mut total = 0;
    let mut samples = [0u64; 96];
    let mut first = 0;
    let mut last = 0;
    for (n, elapsed) in samples.iter_mut().enumerate() {
        let size = SIZES[n % 3];
        let data = &mut block[..size];
        let pattern = |offset: usize| (offset.wrapping_mul(37) ^ n) as u8 ^ seed;
        if write {
            for (i, b) in data.iter_mut().enumerate() {
                *b = pattern(i);
            }
        }
        let start = expect(domain::clock(), "start")?;
        let count = vfs_expect(
            if write {
                file.write(data)
            } else {
                file.read(data)
            },
            "cold transfer",
        )?;
        let finish = expect(domain::clock(), "finish")?;
        *elapsed = finish - start;
        if n == 0 {
            first = finish;
        }
        last = start;
        if count != size || (!write && data.iter().enumerate().any(|(i, &b)| b != pattern(i))) {
            return Err("cold mismatch");
        }
        total += size;
        domain::yield_now();
    }
    if !write && vfs_expect(file.read(&mut block[..1]), "cold EOF")? != 0 {
        return Err("cold tail");
    }
    samples.sort_unstable();
    let tag = if peer { "Peer" } else { "Cold" };
    writeln!(Console, "{tag} window: {first} {last}").map_err(|_| "report window")?;
    let mode = if write { "written" } else { "verified" };
    writeln!(
        Console,
        "{tag} I/O: {total} bytes {mode}, 96 calls, p95 {} ns, max {} ns.",
        samples[91], samples[95]
    )
    .map_err(|_| "console")
}
