#![no_std]
#![no_main]

use core::fmt::Write;
use nova_user::{
    console,
    files::{self, FileError},
    process::{self, Args},
};

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let [name, first, rest @ ..] = args.arguments() else {
        let _ = console::write("Usage: run-write write.elf <name> <text>\n");
        return 2;
    };

    let mut text = [0; nova_abi::args::MAX_ARGUMENT_BYTES];
    let mut length = 0;
    for word in core::iter::once(first).chain(rest) {
        if length != 0 {
            text[length] = b' ';
            length += 1;
        }
        let end = length + word.len();
        text[length..end].copy_from_slice(word.as_bytes());
        length = end;
    }
    // The startup ABI bounds the total argument bytes and supplies ASCII.
    let text = core::str::from_utf8(&text[..length]).expect("validated text arguments");
    match files::write(name, text) {
        Ok(()) => u64::from(console::write("Written.\n").is_err()),
        Err(FileError::Denied) => {
            let _ = console::write("File write access denied.\n");
            1
        }
        Err(error) => {
            let _ = writeln!(console::Console, "File write failed: {error:?}");
            1
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
