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
    let id = expect(domain::spawn(slot, "cold"), "cold worker")?;
    if expect(domain::wait(id), "cold completion")? != TASK_EXITED {
        return Err("cold worker failed");
    }
    Ok(())
}

pub(super) fn exercise() -> Result<(), &'static str> {
    let (mut file, write) = match Handle::open(FILE, vfs::READ) {
        Ok(f) => (f, false),
        Err(vfs::Error::NotFound) => {
            vfs_expect(vfs::create_file(FILE), "cold create")?;
            (
                vfs_expect(Handle::open(FILE, vfs::WRITE), "cold open")?,
                true,
            )
        }
        Err(_) => return Err("cold lookup"),
    };
    let mut block = [0u8; 8192];
    let mut total = 0;
    let mut samples = [0u64; 96];
    for (n, elapsed) in samples.iter_mut().enumerate() {
        let size = SIZES[n % 3];
        let data = &mut block[..size];
        let pattern = |offset: usize| (offset.wrapping_mul(37) ^ n) as u8;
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
        *elapsed = expect(domain::clock(), "finish")? - start;
        if count != size || (!write && data.iter().enumerate().any(|(i, &b)| b != pattern(i))) {
            return Err("cold mismatch");
        }
        total += size;
    }
    if !write && vfs_expect(file.read(&mut block[..1]), "cold EOF")? != 0 {
        return Err("cold tail");
    }
    samples.sort_unstable();
    let mode = if write { "written" } else { "verified" };
    writeln!(
        Console,
        "Cold I/O: {total} bytes {mode}, 96 calls, p95 {} ns, max {} ns.",
        samples[91], samples[95]
    )
    .map_err(|_| "console")
}
