#![no_std]
#![no_main]

use nova_user::{
    console,
    net::{self, NetworkError, TCP_MAX_PAYLOAD, TcpError},
    process::{self, Args},
};

nova_user::entry!(main);

fn main(args: Args<'_>) -> u64 {
    let [message] = args.arguments() else {
        let _ = console::write("Usage: run-tcp tcp.elf <word>\n");
        return 1;
    };
    let mut reply = [0; TCP_MAX_PAYLOAD];
    match net::tcp_exchange(message.as_bytes(), &mut reply) {
        Ok(count) => {
            let text = core::str::from_utf8(&reply[..count]).unwrap_or("<binary reply>");
            u64::from(
                console::write("TCP reply: ")
                    .and_then(|()| console::write(text))
                    .and_then(|()| console::write("\n"))
                    .is_err(),
            )
        }
        Err(error) => {
            let message = match error {
                TcpError::Reset => "TCP connection reset.\n",
                TcpError::Exchange(NetworkError::Denied) => "TCP access denied.\n",
                TcpError::Exchange(NetworkError::Unavailable) => "TCP configuration unavailable.\n",
                TcpError::Exchange(NetworkError::TimedOut) => "TCP reply timed out.\n",
                TcpError::Exchange(NetworkError::BufferTooSmall) => {
                    "TCP exchange exceeds buffer.\n"
                }
                _ => "TCP exchange failed.\n",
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
