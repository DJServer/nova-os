//! Decoder for the standard three-byte PS/2 mouse packet and the four-byte
//! packet of a wheel mouse (IntelliMouse, device ID 3).
//!
//! Byte zero carries the buttons, an always-set synchronization bit, the
//! movement sign bits and the overflow bits. Bytes one and two carry the low
//! eight bits of the X and Y movement. A wheel mouse adds byte three, the
//! wheel movement as a signed byte, positive toward the user. PS/2 counts Y
//! upward; the decoder reports screen coordinates, where Y grows downward.

/// Left button bit in [`Packet::buttons`] and in byte zero.
pub const LEFT: u8 = 1;
/// Right button bit.
pub const RIGHT: u8 = 2;
/// Middle button bit.
pub const MIDDLE: u8 = 4;

const BUTTONS: u8 = LEFT | RIGHT | MIDDLE;
const SYNC: u8 = 1 << 3;
const X_SIGN: u8 = 1 << 4;
const Y_SIGN: u8 = 1 << 5;
const OVERFLOW: u8 = 3 << 6;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Packet {
    /// Rightward movement in device counts.
    pub dx: i16,
    /// Downward movement in device counts.
    pub dy: i16,
    pub buttons: u8,
    /// Wheel notches toward the user (scrolling down) are positive; zero
    /// for a mouse without a wheel.
    pub wheel: i8,
}

#[derive(Default)]
pub struct PacketDecoder {
    bytes: [u8; 4],
    length: usize,
    wheel: bool,
    dropped: u32,
}

impl PacketDecoder {
    /// A decoder for the four-byte packets of a mouse that reported device
    /// ID 3 after the IntelliMouse sample-rate sequence.
    pub fn with_wheel() -> Self {
        Self {
            wheel: true,
            ..Self::default()
        }
    }

    /// Whether packets carry a wheel byte.
    pub fn has_wheel(&self) -> bool {
        self.wheel
    }

    /// Accept one byte from the auxiliary port and return a packet once three
    /// bytes, or four from a wheel mouse, have arrived. A first byte without the synchronization bit is
    /// discarded so the decoder can find the next packet boundary. A packet
    /// with an overflow bit set is dropped: its movement is not trustworthy.
    pub fn push(&mut self, byte: u8) -> Option<Packet> {
        if self.length == 0 && byte & SYNC == 0 {
            self.dropped = self.dropped.saturating_add(1);
            return None;
        }
        self.bytes[self.length] = byte;
        self.length += 1;
        if self.length < if self.wheel { 4 } else { 3 } {
            return None;
        }
        self.length = 0;
        let [status, x, y, wheel] = self.bytes;
        if status & OVERFLOW != 0 {
            self.dropped = self.dropped.saturating_add(1);
            return None;
        }
        Some(Packet {
            dx: movement(x, status & X_SIGN != 0),
            dy: -movement(y, status & Y_SIGN != 0),
            buttons: status & BUTTONS,
            wheel: if self.wheel { wheel as i8 } else { 0 },
        })
    }

    /// Discard a partial packet, for example after the port reported an error
    /// or after bytes were consumed by another reader.
    pub fn reset(&mut self) {
        self.length = 0;
    }

    /// Bytes and packets discarded since the decoder was created.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }
}

fn movement(low: u8, negative: bool) -> i16 {
    i16::from(low) - if negative { 256 } else { 0 }
}
