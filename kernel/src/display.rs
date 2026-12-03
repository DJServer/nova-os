mod glyphs;
#[cfg(feature = "serial-console")]
mod terminal;

use nova_hal::framebuffer::Framebuffer;

use glyphs::glyph;
#[cfg(feature = "serial-console")]
pub use terminal::ScreenConsole;

const BACKGROUND: u32 = 0x10_18_24;
const ACCENT: u32 = 0x64_e8_bc;
const TEXT: u32 = 0xed_f4_f8;
const MUTED: u32 = 0xad_be_d2;

pub fn draw_start_screen(screen: &mut Framebuffer) {
    let (width, height) = screen.dimensions();
    screen.fill_rect(0, 0, width, height, BACKGROUND);
    screen.fill_rect(0, 0, width, 4, ACCENT);

    let scale = (width / 160).clamp(1, 6).min((height / 96).max(1));
    let x = width / 12;
    let y = height / 4;
    let label_scale = scale.div_ceil(2);
    draw_text(screen, x, y, scale, TEXT, b"NOVAOS");
    draw_text(
        screen,
        x,
        y + 12 * scale,
        label_scale,
        MUTED,
        b"COM1 SERIAL",
    );
}

fn draw_text(screen: &mut Framebuffer, x: usize, y: usize, scale: usize, color: u32, text: &[u8]) {
    for (index, &character) in text.iter().enumerate() {
        for (row, mask) in glyph(character).into_iter().enumerate() {
            for column in 0..5 {
                if mask & (1 << (4 - column)) != 0 {
                    screen.fill_rect(
                        x + (index * 6 + column) * scale,
                        y + row * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
    }
}
