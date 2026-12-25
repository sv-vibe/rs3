//! Pairing URLs in QR byte mode. Version 10-L fits up to 271 bytes and always
//! has the same block layout, alignment positions and version information.
const N: usize = 57;
type Grid = [[bool; N]; N];

fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 { product ^= a; }
        a = (a << 1) ^ if a & 128 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    product
}

fn parity(data: &[u8]) -> [u8; 18] {
    let mut divisor = [0; 18];
    divisor[17] = 1;
    let mut root = 1;
    for _ in 0..18 {
        for i in 0..18 {
            divisor[i] = multiply(divisor[i], root) ^ divisor.get(i + 1).copied().unwrap_or(0);
        }
        root = multiply(root, 2);
    }
    let mut remainder = [0; 18];
    for byte in data {
        let factor = byte ^ remainder[0];
        remainder.rotate_left(1);
        remainder[17] = 0;
        for (r, d) in remainder.iter_mut().zip(divisor) {
            *r ^= multiply(factor, d);
        }
    }
    remainder
}

fn codewords(bytes: &[u8]) -> Vec<u8> {
    let len = bytes.len();
    let mut data = vec![0x40 | (len >> 12) as u8, (len >> 4) as u8];
    let mut carry = (len as u8) << 4;
    for &byte in bytes {
        data.push(carry | byte >> 4);
        carry = byte << 4;
    }
    data.push(carry);
    data.extend([0xec, 0x11].into_iter().cycle().take(274 - data.len()));
    let blocks = [&data[..68], &data[68..136], &data[136..205], &data[205..]];
    let ecc = blocks.map(parity);
    let mut result = Vec::with_capacity(346);
    for i in 0..69 {
        result.extend(blocks.iter().filter_map(|block| block.get(i)).copied());
    }
    for i in 0..18 {
        result.extend(ecc.iter().map(|block| block[i]));
    }
    result
}

pub fn pairing(url: &str) -> Option<Grid> {
    if url.len() > 271 { return None; }
    let mut grid = [[false; N]; N];
    let mut reserved = grid;
    let mut set = |x: usize, y: usize, black| {
        grid[y][x] = black;
        reserved[y][x] = true;
    };
    for i in 0..N {
        set(i, 6, i % 2 == 0);
        set(6, i, i % 2 == 0);
    }
    for (cx, cy) in [(3usize, 3usize), (53, 3), (3, 53)] {
        for x in cx.saturating_sub(4)..=(cx + 4).min(N - 1) {
            for y in cy.saturating_sub(4)..=(cy + 4).min(N - 1) {
                set(x, y, matches!(x.abs_diff(cx).max(y.abs_diff(cy)), 0 | 1 | 3));
            }
        }
    }
    for (cx, cy) in [(6usize, 28usize), (28, 6), (28, 28), (28, 50), (50, 28), (50, 50)] {
        for x in cx-2..=cx+2 {
            for y in cy-2..=cy+2 {
                set(x, y, x.abs_diff(cx).max(y.abs_diff(cy)) != 1);
            }
        }
    }
    // BCH-encoded version 10 and format L, mask 0.
    for i in 0..18 {
        let bit = 0x0a4d3 & (1 << i) != 0;
        set(46 + i % 3, i / 3, bit);
        set(i / 3, 46 + i % 3, bit);
    }
    for i in 0..15 {
        let bit = 0x77c4 & (1 << i) != 0;
        let (x, y) = match i {
            0..=5 => (8, i), 6 => (8, 7), 7 => (8, 8), 8 => (7, 8), _ => (14-i, 8),
        };
        set(x, y, bit);
        if i < 8 { set(56-i, 8, bit); } else { set(8, 42+i, bit); }
    }
    set(8, 49, true);
    let data = codewords(url.as_bytes());
    let mut bit = 0;
    for pair in 0..28 {
        let right = 56 - pair * 2 - usize::from(pair >= 25);
        for row in 0..N {
            let y = if pair % 2 == 0 { 56-row } else { row };
            for x in [right, right-1] {
                if !reserved[y][x] {
                    grid[y][x] = (data[bit/8] >> (7-bit%8) & 1 != 0) ^ ((x+y)%2 == 0);
                    bit += 1;
                }
            }
        }
    }
    debug_assert_eq!(bit, data.len()*8);
    Some(grid)
}
