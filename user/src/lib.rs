#![no_std]

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod heap;
