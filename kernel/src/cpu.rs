use core::fmt::{self, Write};
use nova_abi::{
    FRAME_SIZE, Region,
    acpi::{self, Topology},
};
use nova_hal::x86;

use crate::paging::FrameWindow;

// The BSP exclusively uses this buffer once during private-root startup.
static mut TABLE_BUFFER: [u8; acpi::TABLE_BYTES] = [0; acpi::TABLE_BYTES];

pub fn discover(
    window: &mut FrameWindow,
    regions: &[Region],
    rsdp: Option<u64>,
    output: &mut impl Write,
) -> Option<Topology> {
    let (Some(rsdp), Some(bootstrap)) = (rsdp, x86::local_apic_id()) else {
        writeln!(
            output,
            "CPU topology: unavailable (missing ACPI root or local APIC)."
        )
        .unwrap();
        return None;
    };
    let buffer = &raw mut TABLE_BUFFER;
    // SAFETY: Only this startup call uses the static buffer. The physical
    // reader copies reserved RAM through the private root's scratch mapping.
    let topology = acpi::discover(
        rsdp,
        bootstrap,
        unsafe { &mut *buffer },
        |address, bytes| read_firmware(window, regions, address, bytes),
    );
    match topology {
        Ok(topology) => {
            report(output, Some(&topology)).unwrap();
            Some(topology)
        }
        Err(error) => {
            writeln!(output, "CPU topology: unavailable ({error:?}).").unwrap();
            None
        }
    }
}

fn read_firmware(
    window: &mut FrameWindow,
    regions: &[Region],
    mut address: u64,
    mut bytes: &mut [u8],
) -> bool {
    while !bytes.is_empty() {
        let Some(end) = nova_boot::acpi_extent(regions, address) else {
            return false;
        };
        let page_left = FRAME_SIZE - (address % FRAME_SIZE);
        let count = (bytes.len() as u64).min(page_left).min(end - address) as usize;
        let (destination, remaining) = bytes.split_at_mut(count);
        // SAFETY: The validated memory map reserves this range as RAM, and it
        // fits in one physical page. The BSP holds exclusive scratch access.
        if unsafe { window.read_firmware_page(address, destination) }.is_err() {
            return false;
        }
        address += count as u64;
        bytes = remaining;
    }
    true
}

pub fn report(output: &mut impl Write, topology: Option<&Topology>) -> fmt::Result {
    let Some(topology) = topology else {
        return output.write_str("CPU topology: unavailable.\r\n");
    };
    write!(
        output,
        "CPU topology: BSP APIC {}, {} enabled, LAPIC address 0x{:x}.\r\n",
        topology.bootstrap_id,
        topology.processors().len(),
        topology.local_apic_address,
    )?;
    for processor in topology.processors() {
        let role = if processor.apic_id == topology.bootstrap_id {
            "bootstrap"
        } else {
            "secondary"
        };
        write!(
            output,
            "CPU APIC {}, ACPI UID {}, {role}.\r\n",
            processor.apic_id, processor.acpi_uid
        )?;
    }
    Ok(())
}
