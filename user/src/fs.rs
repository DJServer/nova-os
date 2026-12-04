#![no_std]
#![no_main]

use core::fmt::Write;
use nova_user::{
    console,
    process::{self, Args},
    vfs,
};

mod fs_demo;

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    match args.arguments() {
        ["vfs-ls", path] => inspect_vfs(path, vfs::TRAVERSE, list_vfs),
        ["vfs-size", path] => inspect_vfs(path, vfs::READ, size_vfs),
        ["vfs-mkdir", path] => mutation(vfs::create_directory(path)),
        ["vfs-rm", path] => mutation(vfs::remove(path)),
        ["vfs-mv", source, target] => mutation(vfs::rename(source, target)),
        ["vfs-cp", source, target] => mutation(copy_vfs(source, target)),
        ["vfs-cmp", source, target] => compare_vfs(source, target),
        [verb, ..] if verb.starts_with("vfs-") => {
            let _ = console::write(
                "Usage: fs.elf vfs-ls|vfs-size|vfs-mkdir|vfs-rm PATH\n       fs.elf vfs-mv|vfs-cp|vfs-cmp SOURCE TARGET\n",
            );
            2
        }
        arguments => fs_demo::run(arguments),
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}

fn inspect_vfs(
    path: &str,
    right: u64,
    operation: fn(vfs::Handle) -> Result<(), vfs::Error>,
) -> u64 {
    match vfs::Handle::open(path, right).and_then(operation) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(console::Console, "VFS operation failed: {error:?}");
            1
        }
    }
}

fn list_vfs(mut directory: vfs::Handle) -> Result<(), vfs::Error> {
    let mut name = [0; vfs::MAX_NAME];
    while let Some(entry) = directory.next(&mut name)? {
        let _ = writeln!(console::Console, "{entry}");
    }
    Ok(())
}

fn size_vfs(mut file: vfs::Handle) -> Result<(), vfs::Error> {
    let mut buffer = [0; vfs::MAX_READ];
    let mut size = 0;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        size += count;
    }
    let _ = writeln!(console::Console, "{size} bytes");
    Ok(())
}

fn mutation(result: Result<(), vfs::Error>) -> u64 {
    match result {
        Ok(()) => u64::from(console::write("VFS operation completed.\n").is_err()),
        Err(error) => report_error(error),
    }
}

fn copy_vfs(source: &str, target: &str) -> Result<(), vfs::Error> {
    let mut source = vfs::Handle::open(source, vfs::READ)?;
    vfs::create_file(target)?;
    let mut target = vfs::Handle::open(target, vfs::WRITE)?;
    let mut buffer = [0; vfs::MAX_READ];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        target.write(&buffer[..count])?;
    }
}

fn compare_vfs(source: &str, target: &str) -> u64 {
    let compare = || {
        let mut source = vfs::Handle::open(source, vfs::READ)?;
        let mut target = vfs::Handle::open(target, vfs::READ)?;
        let mut left = [0; vfs::MAX_READ];
        let mut right = [0; vfs::MAX_READ];
        let mut total = 0;
        loop {
            let a = source.read(&mut left)?;
            let b = target.read(&mut right)?;
            if a != b || left[..a] != right[..b] {
                return Ok(None);
            }
            if a == 0 {
                return Ok(Some(total));
            }
            total += a;
        }
    };
    match compare() {
        Ok(Some(total)) => u64::from(writeln!(console::Console, "Matched {total} bytes.").is_err()),
        Ok(None) => {
            let _ = console::write("Files differ.\n");
            1
        }
        Err(error) => report_error(error),
    }
}

fn report_error(error: vfs::Error) -> u64 {
    let _ = writeln!(console::Console, "VFS operation failed: {error:?}");
    1
}
