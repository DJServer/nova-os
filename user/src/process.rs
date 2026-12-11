use core::{arch::asm, ptr, slice};
use nova_abi::user::{EXIT_VECTOR, STACK_BASE, STACK_TOP};

pub use nova_abi::args::Arguments as Args;

/// Exit the current task with the given status.
pub fn exit(status: u64) -> ! {
    // SAFETY: The user-exit interrupt retires this task. UD2 traps if it returns.
    unsafe {
        asm!(
            "int {vector}",
            "ud2",
            vector = const EXIT_VECTOR,
            in("rax") status,
            options(nostack, noreturn),
        );
    }
}

#[doc(hidden)]
/// # Safety
/// The stack pointer and argv must be the original registers supplied by
/// NovaOS at process entry. This function must be called once per task.
pub unsafe fn start(stack: u64, argv: u64, main: for<'a> fn(Args<'a>) -> u64) -> ! {
    if argv == 0 {
        exit(main(Args::empty()));
    }
    if !(STACK_BASE..STACK_TOP).contains(&stack) || argv != stack + size_of::<u64>() as u64 {
        exit(126);
    }
    // SAFETY: The entry ABI supplies a live private stack. These bytes lie
    // above the initial RSP and remain untouched by stack growth below it.
    let block = unsafe {
        slice::from_raw_parts(
            ptr::with_exposed_provenance(stack as usize),
            (STACK_TOP - stack) as usize,
        )
    };
    match Args::parse(stack, block) {
        Some(args) => exit(main(args)),
        None => exit(126),
    }
}

pub use nova_abi::elf::StackNote;

/// Ask the kernel for a stack of `bytes`, rounded up to whole pages, in
/// place of the single default page (docs/adr/kernel-user-stack.md). The
/// program must link with `link-general.ld`, which keeps the note.
#[macro_export]
macro_rules! stack_size {
    ($bytes:expr) => {
        #[used]
        #[unsafe(link_section = ".note.nova.stack")]
        static __NOVA_STACK_NOTE: $crate::process::StackNote =
            $crate::process::StackNote::new($bytes);
    };
}

/// Supply the NovaOS entry point for a Rust function of type
/// `fn(nova_user::process::Args<'_>) -> u64`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        ::core::arch::global_asm!(
            r#"
            .section .text.entry,"ax"
            .global _start
        _start:
            mov rdi, rsp
            call __nova_rust_entry
            ud2
        "#
        );

        #[unsafe(no_mangle)]
        unsafe extern "C" fn __nova_rust_entry(stack: u64, argv: u64) -> ! {
            // SAFETY: The entry stub forwards the original RSP and preserves RSI.
            unsafe { $crate::process::start(stack, argv, $main) }
        }
    };
}
