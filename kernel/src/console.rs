use core::{
    fmt::{self, Write},
    mem::MaybeUninit,
};

use nova_abi::Summary;
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, kernel_stack_bottom,
    tasks::{self, Demo},
};

const LINE_LIMIT: usize = 64;

struct ReturnedDemo {
    demo: Demo,
    clean: bool,
}

// Only the BSP uses this handoff. The trampoline abandons the old trap stack.
static mut RETURNED_DEMO: MaybeUninit<ReturnedDemo> = MaybeUninit::uninit();

pub fn enter(serial: &mut Serial, demo: Demo) -> ! {
    serial
        .write_str("\r\nNovaOS boot console. Type help for commands.\r\n")
        .expect("serial console output failed");
    read_and_start(serial, demo)
}

pub fn resume(demo: Demo, clean: bool) -> ! {
    let root = demo.kernel_root;
    let state = (&raw mut RETURNED_DEMO).cast::<ReturnedDemo>();
    // SAFETY: All tasks are retired, the BSP owns this slot, and the new stack
    // entry reads it once. The bootstrap root maps the slot, stacks and code.
    unsafe {
        state.write(ReturnedDemo { demo, clean });
        x86::enter_address_space(
            root,
            kernel_stack_bottom() + STACK_SIZE,
            resume_entry,
            state.cast(),
        )
    }
}

extern "C" fn resume_entry(root: u64, state: *mut ()) -> ! {
    // SAFETY: Only the stack trampoline enters here, with the one live handoff.
    let ReturnedDemo { demo, clean } = unsafe { state.cast::<ReturnedDemo>().read() };
    assert_eq!(root, demo.kernel_root);
    // SAFETY: This is the BSP with interrupts masked and no live tasks.
    let mut serial = unsafe { Serial::init() };
    let status = if clean {
        "Task demo completed."
    } else {
        "Task demo finished with errors."
    };
    write!(serial, "\r\n{status}\r\n").expect("serial console output failed");
    read_and_start(&mut serial, demo)
}

fn read_and_start(serial: &mut Serial, demo: Demo) -> ! {
    read_commands(serial, demo.memory()).expect("serial console output failed");
    // SAFETY: The console only runs under the bootstrap root, with the TSS
    // installed and interrupts masked. Previous tasks have all been retired.
    unsafe { tasks::start(serial, demo, tasks::TASK_COUNT) }
}

fn read_commands(serial: &mut Serial, map: &Summary) -> fmt::Result {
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
