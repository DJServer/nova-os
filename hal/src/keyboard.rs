use nova_abi::keyboard::{Key, Keyboard};

use crate::{input, output};

const DATA: u16 = 0x60;
const CONTROL: u16 = 0x64;
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const AUXILIARY: u8 = 1 << 5;
const BAD_DATA: u8 = 3 << 6;
const POLL_LIMIT: usize = 100_000;

pub struct Ps2Keyboard {
    decoder: Keyboard,
}

impl Ps2Keyboard {
    /// # Safety
    /// The BSP owns the PC's i8042 controller and interrupts are masked.
    pub unsafe fn init() -> Option<Self> {
        command(0xad)?; // Disable the first port while changing the configuration.
        for _ in 0..32 {
            if input(CONTROL) & OUTPUT_FULL == 0 {
                break;
            }
            input(DATA);
        }
        command(0x20)?;
        let config = response()?;
        command(0x60)?;
        send(DATA, (config | 0x40) & !0x01)?; // Translate set 2 and mask IRQ1.
        command(0xae)?;
        for value in [0xf5, 0xf0, 2, 0xf4] {
            send(DATA, value)?;
            if response()? != 0xfa {
                return None;
            }
        }
        Some(Self {
            decoder: Keyboard::default(),
        })
    }

    pub fn poll(&mut self) -> Option<Key> {
        let status = input(CONTROL);
        if status & OUTPUT_FULL == 0 {
            return None;
        }
        let code = input(DATA);
        if status & AUXILIARY != 0 {
            return None;
        }
        if status & BAD_DATA != 0 {
            self.decoder = Keyboard::default();
            return None;
        }
        self.decoder.decode(code)
    }
}

fn command(value: u8) -> Option<()> {
    send(CONTROL, value)
}

fn send(port: u16, value: u8) -> Option<()> {
    for _ in 0..POLL_LIMIT {
        if input(CONTROL) & INPUT_FULL == 0 {
            output(port, value);
            return Some(());
        }
        core::hint::spin_loop();
    }
    None
}

fn response() -> Option<u8> {
    for _ in 0..POLL_LIMIT {
        let status = input(CONTROL);
        if status & OUTPUT_FULL != 0 {
            let byte = input(DATA);
            if status & (BAD_DATA | AUXILIARY) == 0 {
                return Some(byte);
            }
        }
        core::hint::spin_loop();
    }
    None
}
