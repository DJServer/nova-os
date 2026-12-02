use core::fmt::{self, Write};

use nova_abi::Summary;
use nova_hal::Serial;

const LINE_LIMIT: usize = 64;

pub fn run(serial: &mut Serial, map: &Summary) -> fmt::Result {
    serial.write_str("\r\nNovaOS boot console. Type help for commands.\r\n")?;
    let mut buffer = [0; LINE_LIMIT];
    let mut skip_lf = false;
    loop {
        serial.write_str("nova> ")?;
        let Some(length) = read_line(serial, &mut buffer, &mut skip_lf)? else {
            continue;
        };
        let command = core::str::from_utf8(&buffer[..length]).expect("console stores ASCII");
        match command.trim_matches(' ') {
            "" => (),
            "help" => serial.write_str(
                "help     List commands\r\nversion  Show the NovaOS version\r\n\
                 memory   Show usable physical memory\r\nrun      Start the task demo\r\n\
                 halt     Stop the guest CPU\r\n",
            )?,
            "version" => write!(
                serial,
                "Version: NovaOS {} x86_64\r\n",
                env!("CARGO_PKG_VERSION")
            )?,
            "memory" => write!(
                serial,
                "Usable physical memory: {} bytes in {} map entries\r\n",
                map.usable_bytes, map.entries
            )?,
            "run" => return serial.write_str("Starting task demo.\r\n"),
            "halt" => {
                serial.write_str("Halting NovaOS.\r\n")?;
                if cfg!(feature = "serial-console-probe") {
                    nova_hal::test_exit(0x1d);
                }
                nova_hal::halt();
            }
            _ => serial.write_str("Unknown command. Type help for commands.\r\n")?,
        }
    }
}

fn read_line(
    serial: &mut Serial,
    buffer: &mut [u8; LINE_LIMIT],
    skip_lf: &mut bool,
) -> Result<Option<usize>, fmt::Error> {
    let mut length = 0;
    let mut rejected = None;
    loop {
        let Ok(byte) = serial.read_byte() else {
            rejected = Some("Serial receive error.");
            *skip_lf = false;
            continue;
        };
        if core::mem::take(skip_lf) && byte == b'\n' {
            continue;
        }
        if byte == b'\r' || byte == b'\n' {
            *skip_lf = byte == b'\r';
            serial.write_str("\r\n")?;
            if let Some(reason) = rejected {
                write!(serial, "{reason}\r\n")?;
                return Ok(None);
            }
            return Ok(Some(length));
        }
        if rejected.is_some() {
            continue;
        }
        match byte {
            0x08 | 0x7f => {
                if length != 0 {
                    length -= 1;
                    serial.write_str("\x08 \x08")?;
                }
            }
            b' '..=b'~' if length < buffer.len() => {
                buffer[length] = byte;
                length += 1;
                serial.write_char(char::from(byte))?;
            }
            b' '..=b'~' => rejected = Some("Command is too long."),
            _ => rejected = Some("Invalid console input."),
        }
    }
}
