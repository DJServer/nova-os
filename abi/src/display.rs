//! The display grant: how a user-space desktop server sees the framebuffer
//! and receives input. See ADR 0085.

use crate::{keyboard::NavigationKey, pointer::Packet};

/// User virtual address of the framebuffer's first page in a task that holds
/// the display grant. The mapping occupies the second top-level page-table
/// entry, outside every ELF, stack, heap and shared-buffer range.
pub const DISPLAY_BASE: u64 = 1 << 39;
/// Index of the top-level entry that holds the display mapping.
pub const DISPLAY_ROOT_INDEX: usize = 1;
/// Largest framebuffer the mapping covers: one page directory.
pub const DISPLAY_MAX_BYTES: u64 = 1 << 30;

const KIND_SHIFT: u32 = 56;
const KEY: u64 = 1;
const POINTER: u64 = 2;
const NAVIGATION: u64 = 3;

/// Escape, which the keyboard reports as a key event with this byte.
pub const ESCAPE: u8 = 0x1b;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputEvent {
    /// A printable byte, Carriage Return, Backspace or [`ESCAPE`].
    Key(u8),
    Navigation(NavigationKey),
    Pointer(Packet),
}

impl InputEvent {
    /// Pack the event into one register: the kind in the top byte, then a
    /// key byte, a navigation code, or the X and Y movement as 16-bit two's
    /// complement with the buttons and the wheel movement above them.
    pub fn encode(self) -> u64 {
        match self {
            Self::Key(byte) => KEY << KIND_SHIFT | u64::from(byte),
            Self::Navigation(key) => NAVIGATION << KIND_SHIFT | u64::from(key as u8),
            Self::Pointer(Packet {
                dx,
                dy,
                buttons,
                wheel,
            }) => {
                POINTER << KIND_SHIFT
                    | u64::from(wheel as u8) << 40
                    | u64::from(buttons) << 32
                    | u64::from(dy as u16) << 16
                    | u64::from(dx as u16)
            }
        }
    }

    /// Unpack a register that [`Self::encode`] produced.
    pub fn decode(word: u64) -> Option<Self> {
        match word >> KIND_SHIFT {
            KEY if word >> 8 == KEY << (KIND_SHIFT - 8) => Some(Self::Key(word as u8)),
            NAVIGATION if word >> 8 == NAVIGATION << (KIND_SHIFT - 8) => {
                NavigationKey::decode(word as u8).map(Self::Navigation)
            }
            POINTER if word >> 48 == POINTER << (KIND_SHIFT - 48) => Some(Self::Pointer(Packet {
                dx: word as u16 as i16,
                dy: (word >> 16) as u16 as i16,
                buttons: (word >> 32) as u8,
                wheel: (word >> 40) as u8 as i8,
            })),
            _ => None,
        }
    }
}
