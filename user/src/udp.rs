#![no_std]
#![no_main]

use nova_user::{
    console,
    net::{self, UDP_MAX_PAYLOAD, UdpError},
    process::{self, Args},
};

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let [message] = args.arguments() else {
        let _ = console::write("Usage: run-net udp.elf <word>\n");
        return 1;
    };
    let mut reply = [0; UDP_MAX_PAYLOAD];
    match net::exchange(message.as_bytes(), &mut reply) {
        Ok(count) => {
            let text = core::str::from_utf8(&reply[..count]).unwrap_or("<binary reply>");
            u64::from(
                console::write("UDP reply: ")
                    .and_then(|()| console::write(text))
                    .and_then(|()| console::write("\n"))
                    .is_err(),
            )
        }
        Err(error) => {
            let message = match error {
                UdpError::Denied => "UDP access denied.\n",
                UdpError::Unavailable => "UDP configuration unavailable.\n",
                UdpError::TimedOut => "UDP reply timed out.\n",
                _ => "UDP exchange failed.\n",
            };
            let _ = console::write(message);
            1
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
