#![no_std]
#![no_main]

use nova_user::{
    console,
    process::{self, Args},
};

mod list_demo;

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    if !args.arguments().is_empty() {
        let _ = console::write("Usage: ls.elf\n");
        return 2;
    }
    list_demo::show()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
