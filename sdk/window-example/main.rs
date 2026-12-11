//! A counter using the NovaOS window runtime and an ordinary surface grant.

#![no_std]
#![no_main]

use core::fmt::Write;
use nova_user::{
    console::Console,
    process::{self, Args},
    window::{
        self, Application, Canvas, Event, Extent, Rect, SurfaceCanvas, WindowOptions, WindowTitle,
    },
};

nova_user::entry!(main);
// Window programs nest painting and event frames; one page is too little.
nova_user::stack_size!(64 * 1024);

const BACKGROUND: u32 = 0x18_23_34;
const TEXT: u32 = 0xee_f3_fa;
const ACCENT: u32 = 0x64_e8_bc;

struct Counter {
    extent: Extent,
    count: u8,
    focused: bool,
    pressed: bool,
}

impl Counter {
    fn button(&self) -> Rect {
        let (width, height) = self.extent.size();
        Rect::new(
            8,
            42,
            width.saturating_sub(16).min(72),
            height.saturating_sub(42).min(16),
        )
    }

    fn advance(&mut self) {
        self.count = (self.count + 1) % 100;
    }

    fn close(&mut self) {
        let _ = writeln!(Console, "Window SDK: close callback, count {}", self.count);
    }
}

impl Application for Counter {
    fn window_options(&self) -> WindowOptions {
        WindowOptions {
            title: WindowTitle::new("SDK Counter"),
            preferred_extent: Extent::new(260, 116),
        }
    }

    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Focus(focused) => {
                self.focused = focused;
                self.pressed = false;
            }
            Event::Key(b' ' | b'\r') => self.advance(),
            Event::Press { x, y } => {
                self.pressed = self.button().contains(x.into(), y.into());
                return self.pressed;
            }
            Event::Release { x, y } if core::mem::take(&mut self.pressed) => {
                if self.button().contains(x.into(), y.into()) {
                    self.advance();
                }
            }
            _ => return false,
        }
        true
    }

    fn resize(&mut self, extent: Extent) {
        self.extent = extent;
        self.pressed = false;
    }

    fn paint(&self, canvas: &mut SurfaceCanvas<'_>) {
        let (width, height) = self.extent.size();
        canvas.fill_rect(0, 0, width, height, BACKGROUND);
        canvas.text(8, 8, TEXT, b"WINDOW SDK");
        let mut count = *b"COUNT 00";
        count[6] += self.count / 10;
        count[7] += self.count % 10;
        canvas.text(8, 24, TEXT, &count);

        let button = self.button();
        let color = if self.pressed { 0x4c_ba_98 } else { ACCENT };
        canvas.fill_rect(button.x, button.y, button.width, button.height, color);
        if button.width >= 27 && button.height >= 11 {
            canvas.text(button.x + 4, button.y + 3, BACKGROUND, b"ADD");
        }
        if self.focused {
            canvas.fill_rect(0, height.saturating_sub(2), width, 2, ACCENT);
        }
    }
}

fn main(_: Args<'_>) -> u64 {
    window::run_with_close(
        &mut Counter {
            extent: window::RASTER_EXTENT,
            count: 0,
            focused: false,
            pressed: false,
        },
        Counter::close,
    )
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
