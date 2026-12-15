use crate::output;

const MASTER_COMMAND: u16 = 0x20;
const MASTER_MASK: u16 = 0x21;
const SLAVE_COMMAND: u16 = 0xa0;
const SLAVE_MASK: u16 = 0xa1;
const PIT_CHANNEL_0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
pub(super) const IRQ0_VECTOR: u8 = 0x20;
pub(super) const SPURIOUS_VECTOR: u8 = IRQ0_VECTOR + 7;
const SLAVE_VECTOR: u8 = IRQ0_VECTOR + 8;
const PIT_INPUT_HZ: u32 = 1_193_182;
pub const TIMER_HZ: u32 = 100;

/// # Safety
/// Call on the BSP before console wait or task startup with interrupts masked and the IRQ gates installed.
/// The q35 machine must route the legacy PIC interrupt to this CPU.
pub unsafe fn start_timer() {
    // ICW1–4 select edge-triggered cascaded PICs in 8086 mode with manual EOI.
    output(MASTER_MASK, 0xff);
    output(SLAVE_MASK, 0xff);
    for (port, value) in [
        (MASTER_COMMAND, 0x11),
        (SLAVE_COMMAND, 0x11),
        (MASTER_MASK, IRQ0_VECTOR),
        (SLAVE_MASK, SLAVE_VECTOR),
        (MASTER_MASK, 1 << 2),
        (SLAVE_MASK, 2),
        (MASTER_MASK, 1),
        (SLAVE_MASK, 1),
    ] {
        output(port, value);
        output(0x80, 0); // Legacy I/O recovery delay between PIC commands.
    }
    output(MASTER_MASK, 0xff);
    output(SLAVE_MASK, 0xff);
    let reload = (PIT_INPUT_HZ.div_ceil(TIMER_HZ) as u16).to_le_bytes();
    output(PIT_COMMAND, 0x34); // Channel 0, low then high byte, rate generator.
    output(PIT_CHANNEL_0, reload[0]);
    output(PIT_CHANNEL_0, reload[1]);
    output(MASTER_MASK, 0xfe); // IRQ0 is the only enabled source.
}

/// # Safety
/// Call at ring zero once per delivered timer interrupt, with interrupts masked.
pub unsafe fn acknowledge_timer() {
    output(MASTER_COMMAND, 0x20);
}

/// # Safety
/// Call on the BSP with interrupts masked while no user tasks are live.
pub unsafe fn mask_timer() {
    output(MASTER_MASK, 0xff);
}
