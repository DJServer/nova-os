use nova_abi::{
    keyboard::{Key, Keyboard},
    pointer::{Packet, PacketDecoder},
};

use crate::{input, output};

const DATA: u16 = 0x60;
const CONTROL: u16 = 0x64;
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const AUXILIARY: u8 = 1 << 5;
const BAD_DATA: u8 = 3 << 6;
const POLL_LIMIT: usize = 100_000;

const ACK: u8 = 0xfa;
/// Configuration bits: first and second port IRQs, second port clock
/// disable, and scan-code translation.
const KEYBOARD_IRQ: u8 = 1;
const POINTER_IRQ: u8 = 2;
const POINTER_CLOCK_OFF: u8 = 1 << 5;
const TRANSLATE: u8 = 1 << 6;

/// The PC's i8042 controller: a keyboard on the first port and, when the
/// controller has one, a mouse on the auxiliary port. Both are polled.
pub struct Ps2Keyboard {
    decoder: Keyboard,
    pointer: Option<PacketDecoder>,
}

/// One decoded event from either port.
pub enum Input {
    Key(Key),
    Pointer(Packet),
}

impl Ps2Keyboard {
    /// # Safety
    /// The BSP owns the PC's i8042 controller and interrupts are masked.
    pub unsafe fn init() -> Option<Self> {
        // Disable both ports while changing the configuration.
        command(0xad)?;
        command(0xa7)?;
        flush();
        command(0x20)?;
        let config = response(0)?;
        command(0x60)?;
        // Translate set 2, mask both IRQs and leave the auxiliary clock on.
        send(
            DATA,
            (config | TRANSLATE) & !(KEYBOARD_IRQ | POINTER_IRQ | POINTER_CLOCK_OFF),
        )?;
        command(0xae)?;
        for value in [0xf5, 0xf0, 2, 0xf4] {
            send(DATA, value)?;
            if response(0)? != ACK {
                return None;
            }
        }
        Some(Self {
            decoder: Keyboard::default(),
            pointer: enable_pointer().map(|wheel| {
                if wheel {
                    PacketDecoder::with_wheel()
                } else {
                    PacketDecoder::default()
                }
            }),
        })
    }

    pub fn has_pointer(&self) -> bool {
        self.pointer.is_some()
    }

    /// Whether the mouse reports wheel movement.
    pub fn has_wheel(&self) -> bool {
        self.pointer.as_ref().is_some_and(PacketDecoder::has_wheel)
    }

    /// Bytes and packets the pointer decoder discarded.
    pub fn pointer_dropped(&self) -> u32 {
        self.pointer.as_ref().map_or(0, PacketDecoder::dropped)
    }

    /// Discard a partial pointer packet. Call before reading pointer input
    /// after a period in which [`Self::poll`] discarded auxiliary bytes.
    pub fn reset_pointer(&mut self) {
        if let Some(pointer) = &mut self.pointer {
            pointer.reset();
        }
    }

    /// Read one keyboard key. Auxiliary bytes are discarded so that pointer
    /// movement cannot block keyboard input.
    pub fn poll(&mut self) -> Option<Key> {
        match self.read()? {
            (code, false) => self.decoder.decode(code),
            (_, true) => None,
        }
    }

    /// Read one byte from either port and decode it.
    pub fn poll_input(&mut self) -> Option<Input> {
        let (code, auxiliary) = self.read()?;
        if auxiliary {
            return self.pointer.as_mut()?.push(code).map(Input::Pointer);
        }
        self.decoder.decode(code).map(Input::Key)
    }

    /// Read the pending byte and whether it came from the auxiliary port.
    /// A parity or timeout error resets the decoder of the port that sent it.
    fn read(&mut self) -> Option<(u8, bool)> {
        let status = input(CONTROL);
        if status & OUTPUT_FULL == 0 {
            return None;
        }
        let code = input(DATA);
        let auxiliary = status & AUXILIARY != 0;
        if status & BAD_DATA != 0 {
            if auxiliary {
                self.reset_pointer();
            } else {
                self.decoder = Keyboard::default();
            }
            return None;
        }
        Some((code, auxiliary))
    }
}

/// Enable the auxiliary port and put its mouse into stream mode with default
/// settings. Ask for wheel reports with the IntelliMouse sequence: sample
/// rates 200, 100 and 80, after which a wheel mouse reports device ID 3 and
/// sends four-byte packets; the rate then returns to the default 100. Return
/// whether the mouse has a wheel, or `None`, with the port disabled, when no
/// mouse acknowledges.
fn enable_pointer() -> Option<bool> {
    let enabled = command(0xa8).is_some() && pointer_command(0xf6);
    let wheel = enabled
        && [200, 100, 80]
            .into_iter()
            .all(|rate| pointer_command(0xf3) && pointer_command(rate))
        && pointer_command(0xf2)
        && response(AUXILIARY) == Some(3);
    if enabled && pointer_command(0xf3) && pointer_command(100) && pointer_command(0xf4) {
        return Some(wheel);
    }
    let _ = command(0xa7);
    flush();
    None
}

/// Send one byte to the mouse and wait for its acknowledgement.
fn pointer_command(value: u8) -> bool {
    command(0xd4).is_some() && send(DATA, value).is_some() && response(AUXILIARY) == Some(ACK)
}

fn flush() {
    for _ in 0..32 {
        if input(CONTROL) & OUTPUT_FULL == 0 {
            break;
        }
        input(DATA);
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

/// Wait for a byte from the port that `source` selects: zero for the
/// controller or keyboard, [`AUXILIARY`] for the mouse. Bytes from the other
/// port and bytes with errors are discarded.
fn response(source: u8) -> Option<u8> {
    for _ in 0..POLL_LIMIT {
        let status = input(CONTROL);
        if status & OUTPUT_FULL != 0 {
            let byte = input(DATA);
            if status & (BAD_DATA | AUXILIARY) == source {
                return Some(byte);
            }
        }
        core::hint::spin_loop();
    }
    None
}
