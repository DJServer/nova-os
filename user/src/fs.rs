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
        ["vfs-fill", path, bytes] => {
            count(bytes).map_or(2, |bytes| mutation(fill_vfs(path, bytes)))
        }
        ["vfs-check", path, bytes] => count(bytes).map_or(2, |bytes| check_vfs(path, bytes)),
        ["vfs-many", directory, files] => {
            count(files).map_or(2, |files| mutation(many_vfs(directory, files)))
        }
        ["vfs-count", directory] => inspect_vfs(directory, vfs::TRAVERSE, count_vfs),
        [verb, ..] if verb.starts_with("vfs-") => {
            let _ = console::write(
                "Usage: fs.elf vfs-ls|vfs-size|vfs-mkdir|vfs-rm|vfs-count PATH\n       fs.elf vfs-mv|vfs-cp|vfs-cmp SOURCE TARGET\n       fs.elf vfs-fill|vfs-check PATH BYTES\n       fs.elf vfs-many DIRECTORY FILES\n",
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

/// The bytes of one read and one write. The program keeps its one-page
/// stack, so it moves the pieces it used before VFS calls grew.
const READ_PIECE: usize = 256;
const WRITE_PIECE: usize = 512;

fn list_vfs(mut directory: vfs::Handle) -> Result<(), vfs::Error> {
    let mut name = [0; vfs::MAX_NAME];
    while let Some(entry) = directory.next(&mut name)? {
        let _ = writeln!(console::Console, "{entry}");
    }
    Ok(())
}

fn size_vfs(mut file: vfs::Handle) -> Result<(), vfs::Error> {
    let mut buffer = [0; READ_PIECE];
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
    let mut buffer = [0; READ_PIECE];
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
        let mut left = [0; READ_PIECE];
        let mut right = [0; READ_PIECE];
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

fn count(text: &str) -> Option<usize> {
    text.parse().ok()
}

/// The byte at `offset` of a filled file: a pattern that differs in every
/// 512-byte write and repeats nowhere within a sector.
fn pattern(offset: usize) -> u8 {
    ((offset / WRITE_PIECE).wrapping_mul(31) ^ offset.wrapping_mul(7)) as u8
}

/// Create `path` with `bytes` bytes of the fill pattern.
fn fill_vfs(path: &str, bytes: usize) -> Result<(), vfs::Error> {
    vfs::create_file(path)?;
    let mut file = vfs::Handle::open(path, vfs::WRITE)?;
    let mut buffer = [0; WRITE_PIECE];
    let mut written = 0;
    while written < bytes {
        let count = (bytes - written).min(buffer.len());
        for (index, byte) in buffer[..count].iter_mut().enumerate() {
            *byte = pattern(written + index);
        }
        let stored = file.write(&buffer[..count])?;
        if stored != count {
            return Err(vfs::Error::Unexpected(stored as u64));
        }
        written += count;
    }
    Ok(())
}

/// Check that `path` holds exactly `bytes` bytes of the fill pattern.
fn check_vfs(path: &str, bytes: usize) -> u64 {
    let check = || {
        let mut file = vfs::Handle::open(path, vfs::READ)?;
        let mut buffer = [0; READ_PIECE];
        let mut total = 0;
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                return Ok(total == bytes);
            }
            if buffer[..count]
                .iter()
                .enumerate()
                .any(|(index, &byte)| byte != pattern(total + index))
            {
                return Ok(false);
            }
            total += count;
        }
    };
    match check() {
        Ok(true) => u64::from(writeln!(console::Console, "Checked {bytes} bytes.").is_err()),
        Ok(false) => {
            let _ = console::write("Pattern differs.\n");
            1
        }
        Err(error) => report_error(error),
    }
}

/// Create `files` files named `f0`, `f1`, ... in `directory`, each holding
/// its own name.
fn many_vfs(directory: &str, files: usize) -> Result<(), vfs::Error> {
    let mut path = [0; vfs::MAX_PATH];
    for index in 0..files {
        let mut name = Text::new(&mut path);
        let _ = write!(name, "{directory}/f{index}");
        let length = name.length;
        let path = core::str::from_utf8(&path[..length]).map_err(|_| vfs::Error::InvalidPath)?;
        vfs::create_file(path)?;
        let mut file = vfs::Handle::open(path, vfs::WRITE)?;
        file.write(path.as_bytes())?;
    }
    Ok(())
}

fn count_vfs(mut directory: vfs::Handle) -> Result<(), vfs::Error> {
    let mut name = [0; vfs::MAX_NAME];
    let mut entries = 0;
    while directory.next(&mut name)?.is_some() {
        entries += 1;
    }
    let _ = writeln!(console::Console, "{entries} entries");
    Ok(())
}

/// A formatter into a fixed buffer.
struct Text<'a> {
    bytes: &'a mut [u8],
    length: usize,
}

impl<'a> Text<'a> {
    fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, length: 0 }
    }
}

impl Write for Text<'_> {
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
