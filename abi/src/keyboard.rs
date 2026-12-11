#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Byte(u8),
    PageUp,
    PageDown,
    Navigation(NavigationKey),
    Escape,
}

/// Navigation keys reported by display input.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavigationKey {
    Left = 1,
    Right = 2,
    Up = 3,
    Down = 4,
    Home = 5,
    End = 6,
    Delete = 7,
    /// F10 opens or closes the desktop's Apps menu.
    Menu = 8,
    NextWindow = 9,
    PreviousWindow = 10,
    CloseWindow = 11,
    WindowMenu = 12,
    PageUp = 13,
    PageDown = 14,
    /// Alt+Shift switched the keyboard to the Latin layout.
    LayoutLatin = 15,
    /// Alt+Shift switched the keyboard to the Russian layout.
    LayoutCyrillic = 16,
}

impl NavigationKey {
    pub fn decode(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Left),
            2 => Some(Self::Right),
            3 => Some(Self::Up),
            4 => Some(Self::Down),
            5 => Some(Self::Home),
            6 => Some(Self::End),
            7 => Some(Self::Delete),
            8 => Some(Self::Menu),
            9 => Some(Self::NextWindow),
            10 => Some(Self::PreviousWindow),
            11 => Some(Self::CloseWindow),
            12 => Some(Self::WindowMenu),
            13 => Some(Self::PageUp),
            14 => Some(Self::PageDown),
            15 => Some(Self::LayoutLatin),
            16 => Some(Self::LayoutCyrillic),
            _ => None,
        }
    }

    /// Desktop commands have no encoding in the client surface protocol.
    pub const fn compositor_only(self) -> bool {
        matches!(
            self,
            Self::Menu
                | Self::NextWindow
                | Self::PreviousWindow
                | Self::CloseWindow
                | Self::WindowMenu
                | Self::LayoutLatin
                | Self::LayoutCyrillic
        )
    }
}

/// Decoder for the translated PS/2 scan-code set used by the PC controller.
#[derive(Default)]
pub struct Keyboard {
    left_shift: bool,
    right_shift: bool,
    left_alt: bool,
    right_alt: bool,
    left_ctrl: bool,
    right_ctrl: bool,
    /// The Russian layout is active (docs/adr/gui-cyrillic.md).
    cyrillic: bool,
    /// Alt and Shift have been held together with no other key since.
    chord: bool,
    caps_lock: bool,
    caps_down: bool,
    menu_down: bool,
    tab_down: bool,
    f4_down: bool,
    space_down: bool,
    extended: bool,
    pause_remaining: u8,
}

impl Keyboard {
    pub fn decode(&mut self, scan: u8) -> Option<Key> {
        if self.pause_remaining != 0 {
            self.pause_remaining -= 1;
            return None;
        }
        if scan == 0xe0 {
            self.extended = true;
            return None;
        }
        if scan == 0xe1 {
            self.pause_remaining = 5;
            self.extended = false;
            return None;
        }
        if core::mem::take(&mut self.extended) {
            if scan & 0x80 == 0 && scan != 0x38 {
                self.chord = false;
            }
            return match scan {
                0x1c => Some(Key::Byte(b'\r')),
                0x38 | 0xb8 => {
                    self.right_alt = scan == 0x38;
                    self.modifier(scan == 0x38)
                }
                0x1d | 0x9d => {
                    self.right_ctrl = scan == 0x1d;
                    None
                }
                0x47 => Some(Key::Navigation(NavigationKey::Home)),
                0x48 => Some(Key::Navigation(NavigationKey::Up)),
                0x49 => Some(Key::PageUp),
                0x4b => Some(Key::Navigation(NavigationKey::Left)),
                0x4d => Some(Key::Navigation(NavigationKey::Right)),
                0x4f => Some(Key::Navigation(NavigationKey::End)),
                0x50 => Some(Key::Navigation(NavigationKey::Down)),
                0x51 => Some(Key::PageDown),
                0x53 => Some(Key::Navigation(NavigationKey::Delete)),
                _ => None,
            };
        }

        let down = scan & 0x80 == 0;
        let code = scan & 0x7f;
        if down && !matches!(code, 0x2a | 0x36 | 0x38) {
            self.chord = false;
        }
        match code {
            0x2a => {
                self.left_shift = down;
                return self.modifier(down);
            }
            0x36 => {
                self.right_shift = down;
                return self.modifier(down);
            }
            0x38 => {
                self.left_alt = down;
                return self.modifier(down);
            }
            0x1d => self.left_ctrl = down,
            0x3a => {
                if down && !self.caps_down {
                    self.caps_lock = !self.caps_lock;
                }
                self.caps_down = down;
            }
            0x44 => {
                if !core::mem::replace(&mut self.menu_down, down) && down {
                    return Some(Key::Navigation(NavigationKey::Menu));
                }
            }
            0x0f | 0x3e => {
                let held = if code == 0x0f {
                    &mut self.tab_down
                } else {
                    &mut self.f4_down
                };
                let first = !core::mem::replace(held, down) && down;
                if code == 0x0f && down && !(self.left_alt || self.right_alt) {
                    return Some(Key::Byte(b'\t'));
                }
                if first && (self.left_alt || self.right_alt) {
                    let key = match code {
                        0x3e => NavigationKey::CloseWindow,
                        _ if self.left_shift || self.right_shift => NavigationKey::PreviousWindow,
                        _ => NavigationKey::NextWindow,
                    };
                    return Some(Key::Navigation(key));
                }
            }
            0x01 if down => return Some(Key::Escape),
            0x39 => {
                let first = !core::mem::replace(&mut self.space_down, down) && down;
                return if self.left_alt || self.right_alt {
                    first.then_some(Key::Navigation(NavigationKey::WindowMenu))
                } else {
                    down.then_some(Key::Byte(b' '))
                };
            }
            _ if down => {
                let shifted = self.left_shift || self.right_shift;
                let (plain, upper) = keys(code)?;
                // Ctrl with a letter gives its control byte, 1 to 26, in
                // either layout.
                if self.left_ctrl || self.right_ctrl {
                    return plain
                        .is_ascii_lowercase()
                        .then_some(Key::Byte(plain & 0x1f));
                }
                if self.cyrillic
                    && let Some((small, capital)) = russian(code)
                {
                    let letter = small != b'.';
                    let byte = if shifted ^ (self.caps_lock && letter) {
                        capital
                    } else {
                        small
                    };
                    return Some(Key::Byte(byte));
                }
                let byte = if shifted ^ (self.caps_lock && plain.is_ascii_lowercase()) {
                    upper
                } else {
                    plain
                };
                return Some(Key::Byte(byte));
            }
            _ => {}
        }
        None
    }
}

impl Keyboard {
    /// Track Alt+Shift: pressing the second of them starts a chord, and
    /// releasing either ends it and switches the layout, unless another key
    /// came between.
    fn modifier(&mut self, down: bool) -> Option<Key> {
        let alt = self.left_alt || self.right_alt;
        let shift = self.left_shift || self.right_shift;
        if down {
            self.chord = alt && shift;
            return None;
        }
        if !core::mem::take(&mut self.chord) {
            return None;
        }
        self.cyrillic = !self.cyrillic;
        Some(Key::Navigation(if self.cyrillic {
            NavigationKey::LayoutCyrillic
        } else {
            NavigationKey::LayoutLatin
        }))
    }

    /// Whether the Russian layout is active.
    pub fn is_cyrillic(&self) -> bool {
        self.cyrillic
    }
}

/// The Russian layout's small and capital character cells (`crate::text`)
/// of a key, on the standard ЙЦУКЕН positions. Keys it leaves alone give
/// `None`.
fn russian(code: u8) -> Option<(u8, u8)> {
    // Windows-1251: а is 0xE0 and А 0xC0, in alphabet order.
    const fn letter(index: u8) -> (u8, u8) {
        (0xe0 + index, 0xc0 + index)
    }
    const fn of(small: char) -> (u8, u8) {
        letter((small as u32 - 'а' as u32) as u8)
    }
    let pair = match code {
        0x10 => of('й'),
        0x11 => of('ц'),
        0x12 => of('у'),
        0x13 => of('к'),
        0x14 => of('е'),
        0x15 => of('н'),
        0x16 => of('г'),
        0x17 => of('ш'),
        0x18 => of('щ'),
        0x19 => of('з'),
        0x1a => of('х'),
        0x1b => of('ъ'),
        0x1e => of('ф'),
        0x1f => of('ы'),
        0x20 => of('в'),
        0x21 => of('а'),
        0x22 => of('п'),
        0x23 => of('р'),
        0x24 => of('о'),
        0x25 => of('л'),
        0x26 => of('д'),
        0x27 => of('ж'),
        0x28 => of('э'),
        0x29 => (crate::text::SMALL_YO, crate::text::CAPITAL_YO),
        0x2c => of('я'),
        0x2d => of('ч'),
        0x2e => of('с'),
        0x2f => of('м'),
        0x30 => of('и'),
        0x31 => of('т'),
        0x32 => of('ь'),
        0x33 => of('б'),
        0x34 => of('ю'),
        0x35 => (b'.', b','),
        _ => return None,
    };
    Some(pair)
}

fn keys(code: u8) -> Option<(u8, u8)> {
    let (index, plain, shifted): (usize, &[u8], &[u8]) = match code {
        0x02..=0x0d => (usize::from(code - 0x02), b"1234567890-=", b"!@#$%^&*()_+"),
        0x10..=0x1b => (usize::from(code - 0x10), b"qwertyuiop[]", b"QWERTYUIOP{}"),
        0x1e..=0x29 => (
            usize::from(code - 0x1e),
            b"asdfghjkl;'\x60",
            b"ASDFGHJKL:\"~",
        ),
        0x2b..=0x35 => (usize::from(code - 0x2b), b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
        0x0e => return Some((8, 8)),
        0x1c => return Some((b'\r', b'\r')),
        _ => return None,
    };
    Some((plain[index], shifted[index]))
}
