#![no_std]
#![no_main]

use nova_user::process::{self, Args};

mod fs_demo;

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    fs_demo::run(args.arguments())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
