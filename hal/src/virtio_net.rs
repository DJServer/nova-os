use core::{arch::asm, fmt};

use crate::{
    input,
    pci::{Function, RootBus},
};

mod queues;

pub use queues::{DmaMemory, FRAME_CAPACITY, QueueError, QueueSession, Queues};

const TRANSITIONAL_NET_ID: u32 = 0x1000_1af4;
const ETHERNET_CLASS: u32 = 0x0200;
const IO_ENABLED: u32 = 1;
const MAC_FEATURE: u32 = 1 << 5;
const STATUS_FEATURE: u32 = 1 << 16;
const LINK_UP: u8 = 1;

pub struct Adapter {
    address: Function,
    base: u16,
    msix: bool,
    pub mac: [u8; 6],
    pub link_up: Option<bool>,
}

impl Adapter {
    pub fn address(&self) -> impl fmt::Display {
        self.address
    }
}

#[derive(Debug)]
pub enum ProbeError {
    UnsupportedHeader,
    InactiveIo,
    InvalidIoBar,
    InvalidCapabilities,
    MissingMac,
}

/// Inspect the first transitional Virtio Ethernet controller on PCI bus zero.
///
/// # Safety
/// The BSP owns the PCI configuration ports and the firmware-assigned I/O
/// ranges with interrupts masked. The platform implements PCI mechanism 1.
pub unsafe fn probe() -> Result<Option<Adapter>, ProbeError> {
    // SAFETY: The caller provides exclusive use of configuration mechanism 1.
    let bus = unsafe { RootBus::open() };
    let Some((address, _)) = bus.functions().find(|&(address, identity)| {
        identity == TRANSITIONAL_NET_ID && bus.read(address, 8) >> 16 == ETHERNET_CLASS
    }) else {
        return Ok(None);
    };
    if (bus.read(address, 0x0c) >> 16) & 0x7f != 0 {
        return Err(ProbeError::UnsupportedHeader);
    }
    let command_status = bus.read(address, 4);
    if command_status & IO_ENABLED == 0 {
        return Err(ProbeError::InactiveIo);
    }
    let bar = bus.read(address, 0x10);
    if bar & 3 != 1 {
        return Err(ProbeError::InvalidIoBar);
    }
    let base = u16::try_from(bar & !3).map_err(|_| ProbeError::InvalidIoBar)?;
    if base == 0 || base.checked_add(31).is_none() {
        return Err(ProbeError::InvalidIoBar);
    }
    let msix = bus
        .msix_enabled(address, command_status)
        .ok_or(ProbeError::InvalidCapabilities)?;
    let config = base + if msix { 24 } else { 20 };

    let features: u32;
    // SAFETY: BAR0 decodes an assigned I/O region. Offset zero is the
    // read-only 32-bit legacy device features register.
    unsafe {
        asm!("in eax, dx", in("dx") base, out("eax") features,
            options(nomem, nostack, preserves_flags));
    }
    if features & MAC_FEATURE == 0 {
        return Err(ProbeError::MissingMac);
    }
    let mac = core::array::from_fn(|index| input(config + index as u16));
    if mac == [0; 6] || mac[0] & 1 != 0 {
        return Err(ProbeError::MissingMac);
    }
    let link_up = (features & STATUS_FEATURE != 0).then(|| input(config + 6) & LINK_UP != 0);
    Ok(Some(Adapter {
        address,
        base,
        msix,
        mac,
        link_up,
    }))
}
