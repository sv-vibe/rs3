//! The red circle with a number that Windows lays over the task bar button.
pub const SIDE: usize = 32;

/// Rows of five pixels, for 0 to 9 and the plus sign.
const GLYPHS: [[u8; 7]; 11] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
    [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
    [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
];

/// Blue, green, red and alpha for each pixel, from the top left.
pub fn draw(count: usize) -> Vec<u8> {
    let (glyphs, scale): (&[usize], usize) = if count > 9 { (&[9, 10], 2) } else { (&[count], 3) };
    let (width, height) = ((glyphs.len() * 6 - 1) * scale, 7 * scale);
    let (left, top) = ((SIDE - width) / 2, (SIDE - height) / 2);
    let is_ink = |x: usize, y: usize| {
        let (Some(x), Some(y)) = (x.checked_sub(left).map(|x| x / scale), y.checked_sub(top).map(|y| y / scale)) else { return false };
        y < 7 && x % 6 < 5 && glyphs.get(x / 6).is_some_and(|glyph| GLYPHS[*glyph][y] & (0b10000 >> (x % 6)) != 0)
    };
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let from_middle = |at: usize| at as f32 + 0.5 - SIDE as f32 / 2.;
            let edge = SIDE as f32 / 2. - from_middle(x).hypot(from_middle(y));
            let color = if is_ink(x, y) { [255, 255, 255] } else { [0x4d, 0x48, 0xe5] };
            pixels.extend(color);
            pixels.push((edge.clamp(0., 1.) * 255.) as u8);
        }
    }
    pixels
}
