use core::{
    fmt::{self, Write},
    mem::MaybeUninit,
};

use nova_abi::Summary;
use nova_hal::{Serial, x86};

use crate::{
    STACK_SIZE, kernel_stack_bottom,
    tasks::{self, Program, Programs},
};

const LINE_LIMIT: usize = 64;

struct ReturnedProgram {
    programs: Programs,
    program: Program,
    clean: bool,
}

// Only the BSP uses this handoff. The trampoline abandons the old trap stack.
static mut RETURNED_PROGRAM: MaybeUninit<ReturnedProgram> = MaybeUninit::uninit();

pub fn enter(serial: &mut Serial, programs: Programs) -> ! {
    serial
        .write_str("\r\nNovaOS boot console. Type help for commands.\r\n")
        .expect("serial console output failed");
    read_and_start(serial, programs)
}

pub fn resume(programs: Programs, program: Program, clean: bool) -> ! {
    let root = programs.kernel_root;
    let state = (&raw mut RETURNED_PROGRAM).cast::<ReturnedProgram>();
    // SAFETY: All tasks are retired, the BSP owns this slot, and the new stack
    // entry reads it once. The bootstrap root maps the slot, stacks and code.
    unsafe {
        state.write(ReturnedProgram {
            programs,
            program,
            clean,
        });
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
    let ReturnedProgram {
        programs,
        program,
        clean,
    } = unsafe { state.cast::<ReturnedProgram>().read() };
    assert_eq!(root, programs.kernel_root);
    // SAFETY: This is the BSP with interrupts masked and no live tasks.
    let mut serial = unsafe { Serial::init() };
    let status = match (program, clean) {
        (Program::Demo, true) => "Task demo completed.",
        (Program::Demo, false) => "Task demo finished with errors.",
        (Program::Hello, true) => "Program hello completed.",
        (Program::Hello, false) => "Program hello finished with errors.",
        (Program::Increment(_), true) => "Increment completed.",
        (Program::Increment(_), false) => "Increment finished with errors.",
        (Program::Launcher, true) => "Launcher completed.",
        (Program::Launcher, false) => "Launcher finished with errors.",
        (Program::Init, true) => "Init completed.",
        (Program::Init, false) => "Init finished with errors.",
        (Program::Shell, true) => "Shell closed.",
        (Program::Shell, false) => "Shell finished with errors.",
    };
    write!(serial, "\r\n{status}\r\n").expect("serial console output failed");
    read_and_start(&mut serial, programs)
}

fn read_and_start(serial: &mut Serial, programs: Programs) -> ! {
    let program = read_commands(
        serial,
        programs.memory(),
        programs.has_hello(),
        programs.has_shell(),
    )
    .expect("serial console output failed");
    let count = match program {
        Program::Demo => tasks::TASK_COUNT,
        Program::Hello | Program::Launcher | Program::Init | Program::Shell => 1,
        Program::Increment(_) => 2,
    };
    // SAFETY: The console only runs under the bootstrap root, with the TSS
    // installed and interrupts masked. Previous tasks have all been retired.
    unsafe { tasks::start(serial, programs, program, count) }
}

fn read_commands(
    serial: &mut Serial,
    map: &Summary,
    has_hello: bool,
    has_shell: bool,
) -> Result<Program, fmt::Error> {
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
                 run hello  Start the standalone hello program\r\n\
                 run launcher  Start hello through the user launcher\r\n\
                 run init  Start the user service supervisor\r\n\
                 run shell  Open the user shell\r\n\
                 increment <number>  Ask the increment service\r\n\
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
            "run" => {
                serial.write_str("Starting task demo.\r\n")?;
                return Ok(Program::Demo);
            }
            "run hello" if has_hello => {
                serial.write_str("Starting hello.\r\n")?;
                return Ok(Program::Hello);
            }
            "run hello" => serial.write_str("Program hello is unavailable.\r\n")?,
            "run launcher" if has_hello => {
                serial.write_str("Starting launcher.\r\n")?;
                return Ok(Program::Launcher);
            }
            "run launcher" => serial.write_str("Launcher child hello is unavailable.\r\n")?,
            "run init" => {
                serial.write_str("Starting init.\r\n")?;
                return Ok(Program::Init);
            }
            "run shell" if has_shell => {
                serial.write_str("Starting shell.\r\n")?;
                return Ok(Program::Shell);
            }
            "run shell" => serial.write_str("User shell is unavailable.\r\n")?,
            command if command == "increment" || command.starts_with("increment ") => {
                let argument = command["increment".len()..].trim_matches(' ');
                if let Ok(value) = argument.parse::<u64>() {
                    serial.write_str("Starting increment.\r\n")?;
                    return Ok(Program::Increment(value));
                }
                serial.write_str("Usage: increment <unsigned 64-bit decimal integer>\r\n")?;
            }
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
