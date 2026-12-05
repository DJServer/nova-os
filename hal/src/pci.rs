use core::{arch::asm, fmt};

const CONFIG_ADDRESS: u16 = 0xcf8;
const CONFIG_DATA: u16 = 0xcfc;
const CONFIG_ENABLE: u32 = 1 << 31;

#[derive(Clone, Copy)]
pub(crate) struct Function {
    device: u8,
    function: u8,
}

impl fmt::Display for Function {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "00:{:02x}.{}", self.device, self.function)
    }
}

pub(crate) struct RootBus(());

impl RootBus {
    /// # Safety
    /// Mechanism 1 must be available. The sole CPU must own the configuration
    /// ports for this probe, with interrupts masked.
    pub(crate) unsafe fn open() -> Self {
        Self(())
    }

    pub(crate) fn functions(&self) -> impl Iterator<Item = (Function, u32)> + '_ {
        (0..32).flat_map(move |device| {
            let primary = Function {
                device,
                function: 0,
            };
            let identity = self.read(primary, 0);
            let count = if identity as u16 == 0xffff {
                0
            } else if self.read(primary, 0x0c) & (1 << 23) != 0 {
                8
            } else {
                1
            };
            (0..count).filter_map(move |function| {
                let address = Function { device, function };
                let identity = if function == 0 {
                    identity
                } else {
                    self.read(address, 0)
                };
                (identity as u16 != 0xffff).then_some((address, identity))
            })
        })
    }

    pub(crate) fn read(&self, address: Function, offset: u8) -> u32 {
        let selector = configuration_address(address, offset);
        let value;
        // SAFETY: The RootBus owner serializes mechanism 1 accesses. The
        // address selects one aligned configuration dword on bus zero.
        unsafe {
            asm!(
                "out dx, eax",
                "mov dx, {data}",
                "in eax, dx",
                data = const CONFIG_DATA,
                inout("dx") CONFIG_ADDRESS => _,
                inout("eax") selector => value,
                options(nomem, nostack, preserves_flags),
            );
        }
        value
    }

    pub(crate) fn set_command(&self, address: Function, command: u16) {
        let selector = configuration_address(address, 4);
        // SAFETY: The RootBus owner serializes mechanism 1 accesses. A 16-bit
        // write updates COMMAND without rewriting the adjacent W1C STATUS.
        // It can grant or revoke bus mastering, so it is not `nomem`.
        unsafe {
            asm!(
                "out dx, eax",
                "mov dx, {data}",
                "mov ax, cx",
                "out dx, ax",
                data = const CONFIG_DATA,
                inout("dx") CONFIG_ADDRESS => _,
                inout("eax") selector => _,
                in("cx") command,
                options(nostack, preserves_flags),
            );
        }
    }

    pub(crate) fn msix_enabled(&self, address: Function, command_status: u32) -> Option<bool> {
        const CAPABILITIES: u32 = 1 << 20;
        const MSIX: u8 = 0x11;
        if command_status & CAPABILITIES == 0 {
            return Some(false);
        }
        let mut offset = self.read(address, 0x34) as u8;
        // A type 0 header has room for at most 48 aligned capability headers.
        for _ in 0..48 {
            if offset == 0 {
                return Some(false);
            }
            if offset < 0x40 || offset & 3 != 0 {
                return None;
            }
            let header = self.read(address, offset);
            if header as u8 == MSIX {
                return Some(header & (1 << 31) != 0);
            }
            offset = (header >> 8) as u8;
        }
        (offset == 0).then_some(false)
    }
}

fn configuration_address(address: Function, offset: u8) -> u32 {
    CONFIG_ENABLE
        | u32::from(address.device) << 11
        | u32::from(address.function) << 8
        | u32::from(offset & !3)
}
