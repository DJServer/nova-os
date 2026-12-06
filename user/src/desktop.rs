//! The user-space desktop. One image plays three roles:
//!
//! - **Server with clients.** Started by the boot console's `run desktop`, it
//!   may share buffers. It gives each of two clients a surface buffer,
//!   composites their presented frames into the windows and sends keys only
//!   to the client of the focused window. See ADR 0086.
//! - **Standalone server.** Started by the shell's `run-desktop`, it cannot
//!   share buffers and keeps the typed text in its own windows. See ADR 0085.
//! - **Client.** Started by the server with `client N`, it draws into its
//!   surface and presents a frame after each change.
//!
//! The server reports presses, releases, typed text and composited frames on
//! the console after painting them, and returns the screen on Escape.

#![no_std]
#![no_main]

use core::{
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering},
};
use nova_abi::{
    buffers,
    desktop::{self, Desktop, Event, Rect, Target, WINDOWS},
    display::{ESCAPE, InputEvent},
    paint::{Canvas, draw_text},
    surface::{self, Image, Surface},
    user::{TASK_BUSY, TASK_DENIED},
};
use nova_user::{
    console::Console,
    display,
    process::{self, Args},
};

nova_user::entry!(main);

const PIXELS: usize = surface::WIDTH * surface::HEIGHT;

/// The server's copies of the last frame each client presented.
static FRAMES: [[AtomicU32; PIXELS]; WINDOWS] =
    [const { [const { AtomicU32::new(0) }; PIXELS] }; WINDOWS];

fn main(args: Args<'_>) -> u64 {
    match args.arguments() {
        ["client", number] => client(number),
        _ => server(),
    }
}

/// The server's side of one client.
struct Client {
    surface: Surface<'static>,
    /// The last frame copied, or zero before the first.
    frame: u32,
}

fn server() -> u64 {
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
    let mut clients = match start_clients() {
        Ok(clients) => clients,
        Err(reason) => {
            let _ = writeln!(Console, "Desktop clients unavailable: {reason}.");
            return 1;
        }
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
            Some(InputEvent::Key(byte)) => match &clients {
                Some(clients) => {
                    let focus = model.focus();
                    if !clients[focus].surface.send_key(byte) {
                        let _ = writeln!(Console, "Desktop: window {} dropped a key", focus + 1);
                    }
                    continue;
                }
                None => (model.key(byte), true),
            },
            Some(InputEvent::Pointer(packet)) => {
                packets = packets.wrapping_add(1);
                (model.pointer(packet), false)
            }
            None => {
                // Input is idle: take new frames, then paint what changed.
                let presented = clients.as_mut().map_or([None; WINDOWS], collect_frames);
                for &(window, _) in presented.iter().flatten() {
                    damage = damage.union(model.window(window).frame);
                }
                let painted = !damage.is_empty();
                draw(
                    &mut screen,
                    &model,
                    &clients,
                    core::mem::take(&mut damage),
                    scale,
                );
                for (window, frame) in presented.into_iter().flatten() {
                    let _ = writeln!(Console, "Desktop: window {} frame {frame}", window + 1);
                }
                if !painted && clients.is_some() {
                    display::yield_now();
                }
                continue;
            }
        };
        damage = damage.union(update.damage);
        let typed = key && !update.damage.is_empty();
        if update.event.is_some() || typed {
            // Paint before reporting, so the report describes the screen.
            draw(
                &mut screen,
                &model,
                &clients,
                core::mem::take(&mut damage),
                scale,
            );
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

/// Create a surface per window and start its client. Return `None` when the
/// kernel does not let this task share buffers.
fn start_clients() -> Result<Option<[Client; WINDOWS]>, &'static str> {
    let first = match display::create_buffer(surface::PAGES) {
        Ok(address) => address,
        Err(TASK_DENIED) => return Ok(None),
        Err(_) => return Err("no surface buffer"),
    };
    let addresses = [
        first,
        display::create_buffer(surface::PAGES).map_err(|_| "no surface buffer")?,
    ];
    for (index, &address) in addresses.iter().enumerate() {
        let arguments = if index == 0 { "client 1" } else { "client 2" };
        let id = display::spawn_client(arguments).map_err(|_| "spawn failed")?;
        display::grant_buffer(id, address).map_err(|_| "grant failed")?;
    }
    Ok(Some(addresses.map(|address| Client {
        // SAFETY: The kernel maps this buffer read-write into the server
        // until the server exits; the server never destroys it.
        surface: unsafe { surface_at(address) },
        frame: 0,
    })))
}

/// # Safety
/// `address` must map a live read-write surface buffer for the rest of the
/// task's life.
unsafe fn surface_at(address: u64) -> Surface<'static> {
    // SAFETY: The caller guarantees a live mapping of `surface::PAGES`
    // pages, which holds `surface::WORDS` aligned words.
    let words = unsafe {
        core::slice::from_raw_parts(
            core::ptr::with_exposed_provenance::<AtomicU32>(address as usize),
            surface::WORDS,
        )
    };
    Surface::new(words).expect("surface buffers hold every word")
}

/// Copy each newly presented frame and release its client to draw again.
/// Return the windows that changed with their frame numbers.
fn collect_frames(clients: &mut [Client; WINDOWS]) -> [Option<(usize, u32)>; WINDOWS] {
    let mut presented = [None; WINDOWS];
    for (index, client) in clients.iter_mut().enumerate() {
        let frame = client.surface.presented();
        if frame == client.frame {
            continue;
        }
        for (copy, pixel) in FRAMES[index].iter().zip(client.surface.pixels()) {
            copy.store(pixel.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        client.frame = frame;
        client.surface.acknowledge(frame);
        presented[index] = Some((index, frame));
    }
    presented
}

fn draw(
    screen: &mut display::Display,
    model: &Desktop,
    clients: &Option<[Client; WINDOWS]>,
    damage: Rect,
    scale: usize,
) {
    let mut surfaces: [Option<&dyn Image>; WINDOWS] = [None; WINDOWS];
    if let Some(clients) = clients {
        for (index, client) in clients.iter().enumerate() {
            if client.frame != 0 {
                surfaces[index] = Some(&FRAMES[index]);
            }
        }
    }
    desktop::render_with(screen, model, damage, scale, surfaces);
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

/// Client colors: background and text.
const CLIENT_COLORS: [(u32, u32); WINDOWS] = [(0x30_50_a0, 0xff_ff_ff), (0x80_30_50, 0xff_e0_80)];
const CLIENT_TEXT: usize = 15;

fn client(number: &str) -> u64 {
    let index = match number {
        "1" => 0,
        "2" => 1,
        _ => return 2,
    };
    // The server grants the surface right after spawning this client.
    let (address, detail) = loop {
        match display::query_grant(0) {
            Ok(grant) => break grant,
            Err(_) => display::yield_now(),
        }
    };
    if detail != buffers::detail(surface::PAGES as usize, true) {
        return 3;
    }
    // SAFETY: The grant maps the surface read-write until this task exits;
    // the server revokes it only by exiting, which cancels this task.
    let surface = unsafe { surface_at(address) };
    let mut text = [0_u8; CLIENT_TEXT];
    let mut length = 0;
    paint_client(&surface, index, &text[..length]);
    surface.present();
    loop {
        if !surface.may_draw() {
            display::yield_now();
            continue;
        }
        let mut changed = false;
        while let Some(byte) = surface.next_key() {
            match byte {
                // A deliberate fault, to show that the desktop survives it.
                b'!' => {
                    // SAFETY: UD2 raises an invalid-opcode exception; the
                    // kernel retires this task and nothing runs after it.
                    unsafe { core::arch::asm!("ud2", options(nomem, nostack, noreturn)) }
                }
                8 | 0x7f if length != 0 => length -= 1,
                b' '..=b'~' if length < CLIENT_TEXT => {
                    text[length] = byte;
                    length += 1;
                }
                _ => continue,
            }
            changed = true;
        }
        if changed {
            paint_client(&surface, index, &text[..length]);
            surface.present();
        } else {
            display::yield_now();
        }
    }
}

fn paint_client(surface: &Surface<'_>, index: usize, text: &[u8]) {
    let (background, foreground) = CLIENT_COLORS[index];
    let mut canvas = surface.canvas();
    canvas.fill_rect(0, 0, surface::WIDTH, surface::HEIGHT, background);
    let label = [b'C', b'L', b'I', b'E', b'N', b'T', b' ', b'1' + index as u8];
    draw_text(&mut canvas, 4, 4, 1, foreground, &label);
    draw_text(&mut canvas, 4, 16, 1, foreground, text);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
