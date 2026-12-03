use nova_hal::framebuffer::Framebuffer;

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

// Five pixels per row, from the most significant used bit to the least.
fn glyph(character: u8) -> [u8; 7] {
    match character {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'I' => [31, 4, 4, 4, 4, 4, 31],
        b'L' => [16, 16, 16, 16, 16, 16, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'N' => [17, 25, 25, 21, 19, 19, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'V' => [17, 17, 17, 17, 17, 10, 4],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        _ => [0; 7],
    }
}
