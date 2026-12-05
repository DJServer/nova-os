//! The `desktop` console command: a polled event loop over the PS/2 keyboard
//! and mouse that drives the desktop model and repaints the framebuffer. The
//! BSP runs it at the boot prompt with interrupts masked and no live task, so
//! it owns the screen, the i8042 controller and the UART for its duration.
//! Diagnostics go to the serial port only; the screen belongs to the desktop
//! until Escape returns it to the console. See ADR 0084.

use core::fmt::Write;

use nova_abi::{
    desktop::{Desktop, Event, Rect, Target},
    keyboard::Key,
};
use nova_hal::{
    Serial,
    keyboard::{Input, Ps2Keyboard},
};

use crate::display::{self, DesktopScreen, ScreenConsole};

const ESCAPE: u8 = 0x1b;

pub(super) struct Closed {
    pub packets: u32,
    pub dropped: u32,
}

pub(super) fn run(
    serial: &mut Serial,
    console: Option<&mut ScreenConsole>,
    keyboard: Option<&mut Ps2Keyboard>,
) -> Result<Closed, &'static str> {
    let console = console.ok_or("no framebuffer console")?;
    let keyboard = keyboard
        .filter(|keyboard| keyboard.has_pointer())
        .ok_or("no PS/2 mouse")?;
    console.lend(|screen, scale| {
        let (width, height) = screen.dimensions();
        let mut desktop =
            Desktop::new(display::desktop_geometry(width, height, scale)).ok_or("screen too small")?;
        let mut screen = DesktopScreen::new(screen, scale);
        // The console discarded mouse bytes, possibly within a packet.
        keyboard.reset_pointer();
        let dropped = keyboard.pointer_dropped();
        screen.draw(&desktop, Rect::new(0, 0, width, height));
        let (x, y) = desktop.cursor();
        let first = desktop.window(0).frame;
        let second = desktop.window(1).frame;
        report(
            serial,
            format_args!(
                "Desktop: {width}x{height} cursor {x},{y} window 1 {},{} window 2 {},{} size {}x{} title {}. Escape closes.",
                first.x,
                first.y,
                second.x,
                second.y,
                first.width,
                first.height,
                desktop.geometry().title,
            ),
        );
        let mut packets = 0_u32;
        let mut damage = Rect::default();
        loop {
            // The update and whether it came from a typed byte.
            let (update, key) = match keyboard.poll_input() {
                Some(Input::Pointer(packet)) => {
                    packets = packets.wrapping_add(1);
                    (desktop.pointer(packet), false)
                }
                Some(Input::Key(Key::Escape)) => break,
                Some(Input::Key(Key::Byte(byte))) => (desktop.key(byte), true),
                Some(Input::Key(_)) => continue,
                None => match serial.poll_byte() {
                    Some(Ok(ESCAPE)) => break,
                    Some(Ok(byte)) => (desktop.key(byte), true),
                    Some(Err(_)) => continue,
                    None => {
                        // Input is idle: paint what the pending input changed.
                        screen.draw(&desktop, core::mem::take(&mut damage));
                        core::hint::spin_loop();
                        continue;
                    }
                },
            };
            damage = damage.union(update.damage);
            let typed = key && !update.damage.is_empty();
            if update.event.is_some() || typed {
                // Paint before reporting, so the report describes the screen.
                screen.draw(&desktop, core::mem::take(&mut damage));
            }
            if let Some(event) = update.event {
                report_event(serial, &desktop, event);
            } else if typed {
                let focus = desktop.focus();
                let text = core::str::from_utf8(desktop.window(focus).text())
                    .expect("windows keep printable ASCII");
                report(
                    serial,
                    format_args!("Desktop: window {} text \"{text}\"", focus + 1),
                );
            }
        }
        Ok(Closed {
            packets,
            dropped: keyboard.pointer_dropped() - dropped,
        })
    })
}

fn report_event(serial: &mut Serial, desktop: &Desktop, event: Event) {
    match event {
        Event::Press { x, y, target } => {
            let (window, part) = match target {
                Target::Desktop => {
                    report(
                        serial,
                        format_args!("Desktop: press at {x},{y} on the desktop"),
                    );
                    return;
                }
                Target::Title(window) => (window, "title"),
                Target::Body(window) => (window, "body"),
            };
            report(
                serial,
                format_args!(
                    "Desktop: press at {x},{y} on window {} {part}; focus window {}",
                    window + 1,
                    desktop.focus() + 1
                ),
            );
        }
        Event::Release { x, y, moved: None } => {
            report(serial, format_args!("Desktop: release at {x},{y}"));
        }
        Event::Release {
            x,
            y,
            moved: Some((window, left, top)),
        } => report(
            serial,
            format_args!(
                "Desktop: release at {x},{y}; window {} moved to {left},{top}",
                window + 1
            ),
        ),
    }
}

fn report(serial: &mut Serial, line: core::fmt::Arguments<'_>) {
    // The serial port is diagnostic; a stalled transmitter must not stop the
    // desktop.
    let _ = serial.write_fmt(format_args!("{line}\r\n"));
}
