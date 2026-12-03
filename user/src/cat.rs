#![no_std]
#![no_main]

use nova_user::{
    console,
    heap::HeapAllocator,
    process::{self, Args},
};

mod file_demo;

#[global_allocator]
static HEAP: HeapAllocator = HeapAllocator;

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let [name] = args.arguments() else {
        let _ = console::write("Usage: cat.elf <name>\n");
        return 2;
    };
    file_demo::show(name)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
