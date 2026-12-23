use core::{
    fmt::{self, Write},
    mem::MaybeUninit,
};

use nova_abi::{
    Summary,
    boot_options::BootOptions,
    keyboard::{Key, NavigationKey},
};
use nova_hal::{Serial, SerialReceiveError, framebuffer::Framebuffer, keyboard::Ps2Keyboard, x86};

use crate::{
    STACK_SIZE,
    display::ScreenConsole,
    kernel_stack_bottom,
    tasks::{self, Program, Programs},
};

mod network;

pub(crate) use network::Stream as TcpStream;
pub use network::dma_physical as network_dma;

const LINE_LIMIT: usize = 64;

struct Devices {
    screen: Option<ScreenConsole>,
    keyboard: Option<Ps2Keyboard>,
    network_dma: Option<u64>,
    network: network::Config,
    topology: Option<nova_abi::acpi::Topology>,
    /// A display-granted user task owns the screen and the PS/2 input.
    display_claimed: bool,
}

// One owner at a time. Only the BSP's boot console and synchronous user
// console and network gates use this state, with interrupts masked and no nested access.
static mut DEVICES: Devices = Devices {
    screen: None,
    keyboard: None,
    network_dma: None,
    network: network::Config::EMPTY,
    topology: None,
    display_claimed: false,
};

/// # Safety
/// Call once on the BSP before exposing the console, with interrupts masked.
pub unsafe fn initialize(
    screen: Option<Framebuffer>,
    network_dma: Option<u64>,
    topology: Option<nova_abi::acpi::Topology>,
) {
    // SAFETY: At this point the BSP owns the PC keyboard controller.
    let keyboard = if cfg!(feature = "hardware") {
        // Firmware may emulate the controller, and nothing reads it here.
        None
    } else {
        // SAFETY: As above.
        unsafe { Ps2Keyboard::init() }
    };
    let devices = &raw mut DEVICES;
    let screen = screen.and_then(ScreenConsole::new);
    // SAFETY: Only this CPU uses the devices, with interrupts masked.
    #[cfg(feature = "hardware")]
    let screen = screen.or(unsafe { (*devices).screen.take() });
    // SAFETY: This is the first and only initialization of the console devices.
    unsafe {
        devices.write(Devices {
            screen,
            keyboard,
            network_dma,
            network: network::Config::EMPTY,
            topology,
            display_claimed: false,
        })
    };
}

/// Show the boot log on the screen until [`enter`].
///
/// # Safety
/// Call once on the BSP before [`initialize`], with interrupts masked.
#[cfg(feature = "hardware")]
pub unsafe fn open_screen(screen: Framebuffer) {
    devices(|devices| devices.screen = ScreenConsole::new(screen));
    nova_hal::hardware::copy_output(Some(|byte| {
        devices(|devices| {
            if let Some(screen) = &mut devices.screen {
                screen.write(&[byte]);
            }
        });
    }));
}

fn devices<T>(use_devices: impl FnOnce(&mut Devices) -> T) -> T {
    let devices = &raw mut DEVICES;
    // SAFETY: All callers are synchronous handlers on the sole CPU with
    // interrupts masked. The closures here never enter another handler.
    use_devices(unsafe { &mut *devices })
}

fn read_byte(serial: &mut Serial, wakes: &mut u64) -> Result<u8, SerialReceiveError> {
    loop {
        if let Some(byte) = poll_byte(serial) {
            return byte;
        }
        // SAFETY: Only read_commands enters here, on the BSP with IF
        // clear, IRQ0 armed and the idle return gate installed. poll_byte
        // has released device access. No user task or runtime is active.
        unsafe { x86::wait_for_interrupt() };
        *wakes = wakes.saturating_add(1);
    }
}

/// The next byte typed on the keyboard or received on COM1, if one waits.
pub fn poll_byte(serial: &mut Serial) -> Option<Result<u8, SerialReceiveError>> {
    if let Some(byte) = devices(|devices| {
        let key = devices.keyboard.as_mut()?.poll()?;
        if let Some(screen) = &mut devices.screen {
            screen.navigate(key);
        }
        match key {
            Key::Byte(byte) => Some(byte),
            Key::Navigation(NavigationKey::Delete) => Some(0x7f),
            _ => None,
        }
    }) {
        return Some(Ok(byte));
    }
    serial.poll_byte()
}

/// Give the screen and the PS/2 input to a display-granted user task. The
/// console keeps recording text and repaints it on release. See ADR 0085.
pub(crate) fn claim_display() -> Result<(), u64> {
    devices(|devices| {
        if devices.display_claimed {
            return Err(nova_abi::user::TASK_BUSY);
        }
        let (Some(screen), Some(keyboard)) = (&mut devices.screen, &mut devices.keyboard) else {
            return Err(nova_abi::user::TASK_PLATFORM_UNAVAILABLE);
        };
        // The console discarded mouse bytes, possibly within a packet.
        keyboard.reset_pointer();
        screen.suspend();
        devices.display_claimed = true;
        Ok(())
    })
}

/// Take the screen back from a retired display task and repaint the console.
pub(crate) fn release_display() {
    devices(|devices| {
        if core::mem::take(&mut devices.display_claimed)
            && let Some(screen) = &mut devices.screen
        {
            screen.resume();
        }
    });
}

/// Return the next keyboard or pointer event for the display task, encoded
/// for its register. Read at most a few controller bytes per call.
pub(crate) fn read_input() -> Option<u64> {
    use nova_abi::display::{ESCAPE, InputEvent};
    use nova_hal::keyboard::Input;
    devices(|devices| {
        if !devices.display_claimed {
            return None;
        }
        let keyboard = devices.keyboard.as_mut()?;
        for _ in 0..8 {
            let event = match keyboard.poll_input() {
                Some(Input::Key(Key::Byte(byte))) => InputEvent::Key(byte),
                Some(Input::Key(Key::Escape)) => InputEvent::Key(ESCAPE),
                Some(Input::Key(Key::Navigation(key))) => InputEvent::Navigation(key),
                Some(Input::Key(Key::PageUp)) => InputEvent::Navigation(NavigationKey::PageUp),
                Some(Input::Key(Key::PageDown)) => InputEvent::Navigation(NavigationKey::PageDown),
                Some(Input::Pointer(packet)) => InputEvent::Pointer(packet),
                None => continue,
            };
            return Some(event.encode());
        }
        None
    })
}

pub fn mirror(text: &str) {
    devices(|devices| {
        if let Some(screen) = &mut devices.screen {
            screen.write(text.as_bytes());
        }
    });
}

pub(crate) struct Terminal<'a>(pub(crate) &'a mut Serial);

impl Write for Terminal<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        mirror(text);
        self.0.write_str(text)
    }
}

/// How a program ended.
#[derive(Clone, Copy)]
pub struct Outcome {
    /// Every task the program counts ended as expected.
    pub clean: bool,
    /// The desktop session's init gave up on its server after it had
    /// reported why.
    pub desktop_failed: bool,
}

struct ReturnedProgram {
    programs: Programs,
    program: Program,
    outcome: Outcome,
}

// Only the BSP uses this handoff. The trampoline abandons the old trap stack.
static mut RETURNED_PROGRAM: MaybeUninit<ReturnedProgram> = MaybeUninit::uninit();

pub fn enter(serial: &mut Serial, programs: Programs, options: BootOptions) -> ! {
    // The terminal writes to the screen itself. Kernel reports from here on
    // go to COM1 only and leave the results in view.
    #[cfg(feature = "hardware")]
    nova_hal::hardware::copy_output(None);
    #[cfg(feature = "hardware")]
    if options.fixed_work {
        let known = devices(|devices| {
            if let Some(screen) = &mut devices.screen {
                screen.clear();
            }
            devices
                .topology
                .as_ref()
                .map_or(1, |topology| topology.processors().len())
        });
        let memory = programs.memory().usable_bytes;
        crate::hardware::describe(
            &mut Terminal(serial),
            memory,
            (crate::cpusets::present(), known),
        )
        .expect("console output failed");
        if crate::cputime::hz() == 0 {
            crate::hardware::failure(format_args!(
                "No usable clock: the PIT and CPUID gave none."
            ));
            nova_hal::halt();
        }
        if programs.has_domains() {
            start(serial, programs, Program::Tenants);
        }
        crate::hardware::failure(format_args!("The fixed-work program is unavailable."));
        nova_hal::halt();
    }
    let mut terminal = Terminal(serial);
    terminal
        .write_str("\r\nNovaOS boot console. Type help for commands.\r\n")
        .expect("serial console output failed");
    if options.desktop {
        if programs.has_desktop() {
            terminal
                .write_str("Boot option desktop. Starting desktop.\r\n")
                .expect("serial console output failed");
            start(serial, programs, Program::Desktop);
        }
        terminal
            .write_str("Boot option desktop: desktop program is unavailable.\r\n")
            .expect("serial console output failed");
    }
    read_and_start(serial, programs)
}

pub fn resume(programs: Programs, program: Program, outcome: Outcome) -> ! {
    let root = programs.kernel_root;
    let state = (&raw mut RETURNED_PROGRAM).cast::<ReturnedProgram>();
    // SAFETY: All tasks are retired, the BSP owns this slot, and the new stack
    // entry reads it once. The bootstrap root maps the slot, stacks and code.
    unsafe {
        state.write(ReturnedProgram {
            programs,
            program,
            outcome,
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
        outcome: Outcome {
            clean,
            desktop_failed,
        },
    } = unsafe { state.cast::<ReturnedProgram>().read() };
    assert_eq!(root, programs.kernel_root);
    // SAFETY: This is the BSP with interrupts masked and no live tasks.
    let mut serial = unsafe { Serial::init() };
    // The deepest use of the BSP's kernel stack so far, on the serial line
    // only (docs/adr/kernel-terminal-input.md).
    writeln!(
        serial,
        "Kernel stack: peak {} of {STACK_SIZE} bytes",
        crate::kernel_stack_peak()
    )
    .expect("serial console output failed");
    if desktop_failed {
        Terminal(&mut serial)
            .write_str("Type help for console commands, or run desktop to try again.\r\n")
            .expect("serial console output failed");
        read_and_start(&mut serial, programs)
    }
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
        (Program::Buffers, true) => "Buffers completed.",
        (Program::Buffers, false) => "Buffers finished with errors.",
        (Program::Shell, true) => "Shell closed.",
        (Program::Shell, false) => "Shell finished with errors.",
        (Program::Desktop, true) => "Desktop closed.",
        (Program::Desktop, false) => "Desktop finished with errors.",
        (Program::Domains, true) => "Domains completed.",
        (Program::Domains, false) => "Domains finished with errors.",
        (Program::Tenants, true) => "Tenants completed.",
        (Program::Tenants, false) => "Tenants finished with errors.",
        (Program::Cpu, true) => "CPU isolation completed.",
        (Program::Cpu, false) => "CPU isolation finished with errors.",
        (Program::Namespaces, true) => "Namespaces completed.",
        (Program::Namespaces, false) => "Namespaces finished with errors.",
        (Program::Disk, true) => "Disk quotas completed.",
        (Program::Disk, false) => "Disk quotas finished with errors.",
        (Program::Io, true) => "Disk I/O completed.",
        (Program::Io, false) => "Disk I/O finished with errors.",
        (Program::Manager, true) => "Manager stopped.",
        (Program::Manager, false) => "Manager finished with errors.",
    };
    write!(Terminal(&mut serial), "\r\n{status}\r\n").expect("serial console output failed");
    #[cfg(feature = "hardware")]
    crate::hardware::finish(&mut serial);
    #[cfg(not(feature = "hardware"))]
    read_and_start(&mut serial, programs)
}

fn read_and_start(serial: &mut Serial, programs: Programs) -> ! {
    // SAFETY: Both initial entry and resume run with IF clear on the
    // bootstrap root, after IDT setup and before any task is dispatched.
    unsafe { x86::start_timer() };
    let program = read_commands(
        &mut Terminal(serial),
        programs.memory(),
        programs.has_hello(),
        programs.has_shell(),
        programs.has_desktop(),
        programs.has_domains(),
        programs.has_manager(),
    )
    .expect("serial console output failed");
    // SAFETY: No task is running. The BSP left the wait with IF clear.
    unsafe { x86::mask_timer() };
    start(serial, programs, program)
}

fn start(serial: &mut Serial, programs: Programs, program: Program) -> ! {
    let count = match program {
        Program::Demo => tasks::TASK_COUNT,
        Program::Hello
        | Program::Launcher
        | Program::Init
        | Program::Buffers
        | Program::Shell
        | Program::Desktop
        | Program::Domains
        | Program::Tenants
        | Program::Cpu
        | Program::Namespaces
        | Program::Disk
        | Program::Io
        | Program::Manager => 1,
        Program::Increment(_) => 2,
    };
    // SAFETY: The console only runs under the bootstrap root, with the TSS
    // installed and interrupts masked. Previous tasks have all been retired.
    unsafe { tasks::start(serial, programs, program, count) }
}

pub(crate) fn udp_exchange(input: &[u8], output: &mut [u8]) -> Result<usize, u64> {
    let (config, physical) = devices(|devices| (devices.network, devices.network_dma));
    network::exchange(config, physical, input, output)
}

pub(crate) fn tcp_exchange(input: &[u8], output: &mut [u8]) -> Result<usize, u64> {
    let (config, physical) = devices(|devices| (devices.network, devices.network_dma));
    network::tcp_exchange(config, physical, input, output)
}

pub(crate) fn open_tcp_stream() -> Result<TcpStream, u64> {
    let (config, physical) = devices(|devices| (devices.network, devices.network_dma));
    TcpStream::open(config, physical)
}

fn report_network(terminal: &mut Terminal<'_>) -> fmt::Result {
    // SAFETY: The boot console has sole use of the PC I/O ports on the BSP,
    // with all tasks retired and interrupts masked.
    match unsafe { nova_hal::virtio_net::probe() } {
        Ok(Some(adapter)) => {
            let [a, b, c, d, e, f] = adapter.mac;
            let link = match adapter.link_up {
                Some(true) => "up",
                Some(false) => "down",
                None => "unknown",
            };
            write!(
                terminal,
                "Virtio net {} MAC {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}, link {link}\r\n",
                adapter.address()
            )
        }
        Ok(None) => terminal.write_str("Virtio net: adapter not found.\r\n"),
        Err(error) => write!(terminal, "Virtio net: adapter unavailable ({error:?}).\r\n"),
    }
}

fn read_commands(
    terminal: &mut Terminal<'_>,
    map: &Summary,
    has_hello: bool,
    has_shell: bool,
    has_desktop: bool,
    has_domains: bool,
    has_manager: bool,
) -> Result<Program, fmt::Error> {
    let mut buffer = [0; LINE_LIMIT];
    let mut skip_lf = false;
    let mut wakes = 0;
    loop {
        terminal.write_str("nova> ")?;
        let Some(length) = read_line(terminal, &mut buffer, &mut skip_lf, &mut wakes)? else {
            continue;
        };
        let command = core::str::from_utf8(&buffer[..length]).expect("console stores ASCII");
        match command.trim_matches(' ') {
            "" => (),
            "help" => terminal.write_str(
                "help     List commands\r\nversion  Show the NovaOS version\r\n\
                 memory   Show usable physical memory\r\nrun      Start the task demo\r\n\
                 cpus     Show the processor inventory\r\n\
                 run hello  Start the standalone hello program\r\n\
                 run launcher  Start hello through the user launcher\r\n\
                 run init  Start the user service supervisor\r\n\
                 run shell  Open the user shell\r\n\
                 run desktop  Open the desktop with two client windows\r\n\
                 run domains  Exercise resource domains\r\n\
                 run tenants  Run 64 tenants with guarantees (run cpu: CPU)\r\n\
                 increment <number>  Ask the increment service\r\n\
                 binary <name>  Verify a saved binary\r\n\
                 block-cache  Show /data sector cache counters\r\n\
                 net      Inspect the Virtio network adapter\r\n\
                 net probe  Exchange ARP frames with the QEMU gateway\r\n\
                 net ipv4   Request an IPv4 address and ping the DHCP server\r\n\
                 net config  Show the saved IPv4 configuration\r\n\
                 net lookup <name>  Resolve an IPv4 address\r\n\
                 net peer <host:port>  Select the UDP peer\r\n\
                 halt     Stop the guest CPU\r\n",
            )?,
            #[cfg(feature = "serial-console-probe")]
            "idle-wakes" => write!(terminal, "Boot console wakes: {wakes}\r\n")?,
            "version" => write!(
                terminal,
                "Version: NovaOS {} x86_64\r\n",
                env!("CARGO_PKG_VERSION")
            )?,
            "memory" => write!(
                terminal,
                "Usable physical memory: {} bytes in {} map entries\r\n",
                map.usable_bytes, map.entries
            )?,
            "cpus" => {
                let topology = devices(|devices| devices.topology);
                crate::cpu::report(terminal, topology.as_ref())?;
            }
            "block-cache" => {
                // SAFETY: At the boot prompt, the BSP owns storage with interrupts
                // masked and no live user task or storage callback.
                match unsafe { crate::storage::cache_stats() } {
                    Some(stats) => write!(
                        terminal,
                        "Block cache: hits={} misses={} writes={} errors={}\r\n",
                        stats.hits, stats.misses, stats.writes, stats.errors,
                    )?,
                    None => terminal.write_str("Block cache: /data unavailable.\r\n")?,
                }
            }
            "net" => report_network(terminal)?,
            "net config" => devices(|devices| devices.network).show(terminal)?,
            command if command.starts_with("net lookup ") => {
                network::lookup_command(terminal, command[11..].trim())?;
            }
            command if command.starts_with("net peer ") => {
                network::peer_command(terminal, command[9..].trim())?;
            }
            "net ipv4" => {
                let physical = devices(|devices| devices.network_dma);
                network::ipv4(terminal, physical)?;
            }
            "net probe" => {
                let physical = devices(|devices| devices.network_dma);
                network::probe(terminal, physical)?;
            }

            "run" => {
                terminal.write_str("Starting task demo.\r\n")?;
                return Ok(Program::Demo);
            }
            "run hello" if has_hello => {
                terminal.write_str("Starting hello.\r\n")?;
                return Ok(Program::Hello);
            }
            "run hello" => terminal.write_str("Program hello is unavailable.\r\n")?,
            "run launcher" if has_hello => {
                terminal.write_str("Starting launcher.\r\n")?;
                return Ok(Program::Launcher);
            }
            "run launcher" => terminal.write_str("Launcher child hello is unavailable.\r\n")?,
            "run init" => {
                terminal.write_str("Starting init.\r\n")?;
                return Ok(Program::Init);
            }
            "run buffers" if has_hello => {
                terminal.write_str("Starting buffers.\r\n")?;
                return Ok(Program::Buffers);
            }
            "run buffers" => terminal.write_str("Buffer programs in hello are unavailable.\r\n")?,
            "run shell" if has_shell => {
                terminal.write_str("Starting shell.\r\n")?;
                return Ok(Program::Shell);
            }
            "run shell" => terminal.write_str("User shell is unavailable.\r\n")?,
            "run desktop" if has_desktop => {
                terminal.write_str("Starting desktop.\r\n")?;
                return Ok(Program::Desktop);
            }
            "run desktop" => terminal.write_str("Desktop program is unavailable.\r\n")?,
            "run domains" if has_domains => {
                terminal.write_str("Starting domains.\r\n")?;
                return Ok(Program::Domains);
            }
            "run domains" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            #[cfg(any(feature = "lock-profile", feature = "fixed-work"))]
            "run unobserved" if has_domains => {
                crate::ap::observer::disable_for_boot();
                terminal.write_str("Starting tenants without observer.\r\n")?;
                return Ok(Program::Tenants);
            }
            "run tenants" if has_domains => {
                terminal.write_str("Starting tenants.\r\n")?;
                return Ok(Program::Tenants);
            }
            "run tenants" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            #[cfg(feature = "period-probe")]
            "run cpu unobserved" if has_domains => {
                crate::ap::observer::disable_for_boot();
                terminal.write_str("Starting CPU isolation without observer.\r\n")?;
                return Ok(Program::Cpu);
            }
            "run cpu" if has_domains => {
                terminal.write_str("Starting CPU isolation.\r\n")?;
                return Ok(Program::Cpu);
            }
            "run cpu" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            "run namespaces" if has_domains => {
                terminal.write_str("Starting namespaces.\r\n")?;
                return Ok(Program::Namespaces);
            }
            "run namespaces" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            "run disk" if has_domains => {
                terminal.write_str("Starting disk quotas.\r\n")?;
                return Ok(Program::Disk);
            }
            "run disk" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            "run io" if has_domains => {
                terminal.write_str("Starting disk I/O.\r\n")?;
                return Ok(Program::Io);
            }
            "run io" => terminal.write_str("Domain programs are unavailable.\r\n")?,
            "run manager" if has_manager => {
                terminal.write_str("Starting manager.\r\n")?;
                return Ok(Program::Manager);
            }
            "run manager" => terminal.write_str("The resource manager is unavailable.\r\n")?,
            command if command == "increment" || command.starts_with("increment ") => {
                let argument = command["increment".len()..].trim_matches(' ');
                if let Ok(value) = argument.parse::<u64>() {
                    terminal.write_str("Starting increment.\r\n")?;
                    return Ok(Program::Increment(value));
                }
                terminal.write_str("Usage: increment <unsigned 64-bit decimal integer>\r\n")?;
            }
            "binary" => terminal.write_str("Usage: binary <name>\r\n")?,
            command if command.starts_with("binary ") => {
                let name = command["binary ".len()..].trim_matches(' ');
                // SAFETY: No user tasks are live and the BSP owns the
                // data controller with interrupts masked at the boot prompt.
                match unsafe { crate::storage::verify_binary(name) } {
                    Ok(info) => write!(
                        terminal,
                        "Binary {name}: {} bytes, checksum {:08x}\r\n",
                        info.bytes, info.checksum
                    )?,
                    Err(nova_abi::user::TASK_DISK_UNAVAILABLE) => {
                        terminal.write_str("Data disk unavailable.\r\n")?
                    }
                    Err(nova_abi::user::TASK_FILE_MISSING) => {
                        terminal.write_str("Saved binary not found.\r\n")?
                    }
                    Err(nova_abi::user::TASK_INVALID_FILE_NAME) => {
                        terminal.write_str("Invalid file name.\r\n")?
                    }
                    Err(_) => terminal.write_str("Could not verify saved binary.\r\n")?,
                }
            }
            "halt" => {
                terminal.write_str("Halting NovaOS.\r\n")?;
                if cfg!(feature = "serial-console-probe") {
                    // SAFETY: Test features run only under QEMU with isa-debug-exit at 0xf4.
                    unsafe { nova_hal::test_exit(0x1d) }
                }
                nova_hal::halt();
            }
            _ => terminal.write_str("Unknown command. Type help for commands.\r\n")?,
        }
    }
}

fn read_line(
    terminal: &mut Terminal<'_>,
    buffer: &mut [u8; LINE_LIMIT],
    skip_lf: &mut bool,
    wakes: &mut u64,
) -> Result<Option<usize>, fmt::Error> {
    let mut length = 0;
    let mut rejected = None;
    loop {
        let Ok(byte) = read_byte(terminal.0, wakes) else {
            rejected = Some("Serial receive error.");
            *skip_lf = false;
            continue;
        };
        if core::mem::take(skip_lf) && byte == b'\n' {
            continue;
        }
        if byte == b'\r' || byte == b'\n' {
            *skip_lf = byte == b'\r';
            terminal.write_str("\r\n")?;
            if let Some(reason) = rejected {
                write!(terminal, "{reason}\r\n")?;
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
                    terminal.write_str("\x08 \x08")?;
                }
            }
            b' '..=b'~' if length < buffer.len() => {
                buffer[length] = byte;
                length += 1;
                terminal.write_char(char::from(byte))?;
            }
            b' '..=b'~' => rejected = Some("Command is too long."),
            _ => rejected = Some("Invalid console input."),
        }
    }
}
