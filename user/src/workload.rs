//! A tenant workload for the resource manager (ADR 0131), installed as a
//! package. It counts its starts in `/data/boots` of its tenant's
//! namespace, keeps a 16 KiB file `/data/work` and then computes and yields
//! until its tenant is destroyed or the manager stops. Its argument is its
//! tenant's name.

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_abi::user::TASK_DENIED;
use nova_user::{
    console::Console,
    domain,
    process::Args,
    vfs::{self, Handle},
};

nova_user::entry!(main);
// The work file's block is written from the stack.
nova_user::stack_size!(32 * 1024);

const BOOTS: &str = "/data/boots";
const WORK: &str = "/data/work";
const WORK_BYTES: usize = 16 * 1024;
/// Decimal digits of the start count, padded so that a rewrite keeps the
/// file's length.
const DIGITS: usize = 8;

fn main(args: Args<'_>) -> u64 {
    let name = args.arguments().first().copied().unwrap_or("tenant");
    if let Err(reason) = confined() {
        let _ = writeln!(Console, "Workload {name}: FAILED: {reason}");
        return 1;
    }
    match count(name) {
        Ok(()) => {}
        Err(reason) => {
            let _ = writeln!(Console, "Workload {name}: FAILED: {reason}");
            return 1;
        }
    }
    let mut state = 1_u64;
    loop {
        for _ in 0..10_000 {
            state = core::hint::black_box(
                state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1),
            );
        }
        domain::yield_now();
    }
}

/// Check what a tenant's workload cannot do: start packages, read the
/// console, or reach the manager's configuration outside its namespace.
fn confined() -> Result<(), &'static str> {
    if domain::spawn_package(0, "workload", "") != Err(TASK_DENIED) {
        return Err("a tenant started a package");
    }
    if domain::poll_console() != Err(TASK_DENIED) {
        return Err("a tenant read the console");
    }
    if Handle::open("/data/manager/tenants.conf", vfs::READ).err() != Some(vfs::Error::NotFound) {
        return Err("a tenant reached the manager's configuration");
    }
    Ok(())
}

fn count(name: &str) -> Result<(), &'static str> {
    match vfs::create_file(BOOTS) {
        Ok(()) | Err(vfs::Error::Exists) => {}
        Err(_) => return Err("the start count cannot be created"),
    }
    let mut file = Handle::open(BOOTS, vfs::READ | vfs::WRITE)
        .map_err(|_| "the start count cannot be opened")?;
    let mut digits = [0_u8; DIGITS];
    let read = file
        .read(&mut digits)
        .map_err(|_| "the start count cannot be read")?;
    let boots = core::str::from_utf8(&digits[..read])
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0)
        + 1;
    let mut text = [b'0'; DIGITS];
    let mut value = boots;
    for digit in text.iter_mut().rev() {
        *digit = b'0' + (value % 10) as u8;
        value /= 10;
    }
    file.seek(0)
        .map_err(|_| "the start count cannot be rewound")?;
    if file.write(&text) != Ok(DIGITS) {
        return Err("the start count cannot be written");
    }
    drop(file);
    match vfs::create_file(WORK) {
        Ok(()) => {
            let mut work =
                Handle::open(WORK, vfs::WRITE).map_err(|_| "the work file cannot be opened")?;
            let block = [0x5a_u8; 4096];
            for _ in 0..WORK_BYTES / block.len() {
                if work.write(&block) != Ok(block.len()) {
                    return Err("the work file cannot be written");
                }
            }
        }
        Err(vfs::Error::Exists) => {}
        Err(_) => return Err("the work file cannot be created"),
    }
    // One console call, so that no other output splits the line.
    let mut line = [0_u8; 64];
    let mut cursor = Cursor {
        bytes: &mut line,
        length: 0,
    };
    writeln!(cursor, "Workload {name}: start {boots}.").map_err(|_| "the line is too long")?;
    let length = cursor.length;
    let text = core::str::from_utf8(&line[..length]).map_err(|_| "console")?;
    nova_user::console::write(text).map_err(|_| "console")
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

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    nova_user::process::exit(101)
}
