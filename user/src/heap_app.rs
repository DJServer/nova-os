#![no_std]
#![no_main]

mod heap_demo;

core::arch::global_asm!(
    r#"
    .section .text.entry,"ax"
    .global _start
_start:
    call nova_heap_demo
    int {exit}
    ud2
"#,
    exit = const nova_abi::user::EXIT_VECTOR,
);

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: The instruction terminates only this user task.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
