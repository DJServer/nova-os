#![no_std]
#![no_main]

use core::fmt::Write;
use nova_user::{
    console::{self, Console},
    net::{NetworkError, TcpError, TcpStream},
    process::{self, Args},
};

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let [argument] = args.arguments() else {
        let _ = console::write("Usage: run-tcp stream.elf <bytes>\n");
        return 1;
    };
    let result = match *argument {
        "fault" | "exit-open" => TcpStream::connect().map(|stream| {
            core::mem::forget(stream);
            if *argument == "fault" {
                // SAFETY: UD2 faults only this user task and exercises kernel teardown.
                unsafe { core::arch::asm!("ud2", options(noreturn)) };
            }
        }),
        text => match text.parse::<usize>() {
            Ok(length @ 1..=131_072) => transfer(length),
            _ => {
                let _ = console::write("Choose a byte count from 1 to 131072.\n");
                return 1;
            }
        },
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(Console, "TCP stream failed: {error:?}");
            1
        }
    }
}

fn transfer(length: usize) -> Result<(), TcpError> {
    let mut stream = TcpStream::connect()?;
    let mut sent = 0;
    let mut request = [0; 311];
    while sent < length {
        let count = request.len().min(length - sent);
        for (index, byte) in request[..count].iter_mut().enumerate() {
            *byte = b'a' + ((sent + index) % 26) as u8;
        }
        sent += stream.write(&request[..count])?;
    }
    stream.finish()?;
    let mut received = 0usize;
    let mut hash = 0x811c9dc5u32;
    let mut reply = [0; 127];
    let mut timeouts = 0;
    loop {
        match stream.read(&mut reply) {
            Ok(0) => break,
            Ok(count) => {
                received += count;
                for &byte in &reply[..count] {
                    hash = (hash ^ u32::from(byte)).wrapping_mul(0x1000193);
                }
                timeouts = 0;
            }
            Err(TcpError::Exchange(NetworkError::TimedOut)) if timeouts < 3 => timeouts += 1,
            Err(error) => return Err(error),
        }
    }
    stream.close()?;
    let _ = writeln!(
        Console,
        "TCP stream sent {sent} bytes, received {received} bytes, checksum {hash:08x}."
    );
    Ok(())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
