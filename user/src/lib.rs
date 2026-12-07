#![no_std]

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod files;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod heap;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod console;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod display;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod domain;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod net;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod process;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod vfs;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod window;
