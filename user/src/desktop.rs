//! The user-space desktop server: two windows and a cursor driven by the
//! keyboard and mouse that the display grant delivers. It reports presses,
//! releases and typed text on the console after painting them, and returns
//! the screen when Escape closes it. See ADR 0085.

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_abi::{
    desktop::{self, Desktop, Event, Rect, Target},
    display::{ESCAPE, InputEvent},
    user::{TASK_BUSY, TASK_DENIED},
};
use nova_user::{
    console::Console,
    display,
    process::{self, Args},
};

nova_user::entry!(main);

fn main(_: Args<'_>) -> u64 {
    let mut screen = match display::attach() {
        Ok(screen) => screen,
        Err(status) => {
            let reason = match status {
                TASK_DENIED => "access denied",
                TASK_BUSY => "in use",
                _ => "unavailable",
            };
            let _ = writeln!(Console, "Display {reason}.");
            return 1;
        }
    };
    let (width, height) = screen.dimensions();
    let scale = desktop::text_scale(width, height);
    let Some(mut model) = Desktop::new(desktop::geometry(width, height, scale)) else {
        let _ = writeln!(Console, "Display too small.");
        return 1;
    };
    desktop::render(&mut screen, &model, Rect::new(0, 0, width, height), scale);
    let (x, y) = model.cursor();
    let (first, second) = (model.window(0).frame, model.window(1).frame);
    let _ = writeln!(
        Console,
        "Desktop: {width}x{height} cursor {x},{y} window 1 {},{} window 2 {},{} size {}x{} title {}. Escape closes.",
        first.x,
        first.y,
        second.x,
        second.y,
        first.width,
        first.height,
        model.geometry().title,
    );
    let mut packets = 0_u32;
    let mut damage = Rect::default();
    loop {
        let (update, key) = match display::read_input() {
            Some(InputEvent::Key(ESCAPE)) => break,
            Some(InputEvent::Key(byte)) => (model.key(byte), true),
            Some(InputEvent::Pointer(packet)) => {
                packets = packets.wrapping_add(1);
                (model.pointer(packet), false)
            }
            None => {
                // Input is idle: paint what the pending input changed.
                desktop::render(&mut screen, &model, core::mem::take(&mut damage), scale);
                continue;
            }
        };
        damage = damage.union(update.damage);
        let typed = key && !update.damage.is_empty();
        if update.event.is_some() || typed {
            // Paint before reporting, so the report describes the screen.
            desktop::render(&mut screen, &model, core::mem::take(&mut damage), scale);
        }
        if let Some(event) = update.event {
            report(&model, event);
        } else if typed {
            let focus = model.focus();
            let text = core::str::from_utf8(model.window(focus).text()).unwrap_or("");
            let _ = writeln!(Console, "Desktop: window {} text \"{text}\"", focus + 1);
        }
    }
    let _ = writeln!(Console, "Desktop closed: {packets} pointer packets.");
    0
}

fn report(model: &Desktop, event: Event) {
    let _ = match event {
        Event::Press {
            x,
            y,
            target: Target::Desktop,
        } => writeln!(Console, "Desktop: press at {x},{y} on the desktop"),
        Event::Press {
            x,
            y,
            target: target @ (Target::Title(window) | Target::Body(window)),
        } => {
            let part = if matches!(target, Target::Title(_)) {
                "title"
            } else {
                "body"
            };
            writeln!(
                Console,
                "Desktop: press at {x},{y} on window {} {part}; focus window {}",
                window + 1,
                model.focus() + 1
            )
        }
        Event::Release { x, y, moved: None } => writeln!(Console, "Desktop: release at {x},{y}"),
        Event::Release {
            x,
            y,
            moved: Some((window, left, top)),
        } => writeln!(
            Console,
            "Desktop: release at {x},{y}; window {} moved to {left},{top}",
            window + 1
        ),
    };
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
