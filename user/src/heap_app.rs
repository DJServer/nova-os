#![no_std]
#![no_main]

mod heap_demo;

nova_user::entry!(main);

fn main(_: nova_user::process::Args<'_>) -> u64 {
    heap_demo::nova_heap_demo()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: The instruction terminates only this user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
