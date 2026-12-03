#![no_std]
#![no_main]

use nova_user::{
    console,
    process::{self, Args},
};

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let mut separator = "";
    for argument in args.arguments() {
        if console::write(separator)
            .and_then(|()| console::write(argument))
            .is_err()
        {
            return 1;
        }
        separator = " ";
    }
    u64::from(console::write("\n").is_err())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
