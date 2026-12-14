//! ISO/IEC 18004 Byte-mode QR Code encoder (Versions 1..4, Error Correction Level M).
//! Generates crisp scannable SVG matrices locally with zero external dependencies.

struct QrSpec {
    size: usize,
    max_bytes: usize,
    block_data: usize,
    blocks: usize,
    ec_per_block: usize,
    align: &'static [usize],
}

const SPECS: &[QrSpec] = &[
    QrSpec {
        size: 21,
        max_bytes: 14,
        block_data: 16,
        blocks: 1,
        ec_per_block: 10,
        align: &[],
    },
    QrSpec {
        size: 25,
        max_bytes: 26,
        block_data: 28,
        blocks: 1,
        ec_per_block: 16,
        align: &[6, 18],
    },
    QrSpec {
        size: 29,
        max_bytes: 42,
        block_data: 44,
        blocks: 1,
        ec_per_block: 26,
        align: &[6, 22],
    },
    QrSpec {
        size: 33,
        max_bytes: 62,
        block_data: 32,
        blocks: 2,
        ec_per_block: 18,
        align: &[6, 26],
    },
];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            r ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    r
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut g = vec![0u8; degree + 1];
    g[degree] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            g[j] = gf_mul(g[j], root) ^ g[j + 1];
        }
        g[degree] = gf_mul(g[degree], root);
        root = gf_mul(root, 2);
    }
    g
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.copy_within(1.., 0);
        rem[ec_len - 1] = 0;
        for (i, r) in rem.iter_mut().enumerate() {
            *r ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

fn format_bits_level_m(mask: u8) -> u16 {
    // Error correction Level M = 00 -> 5-bit value = mask (0..7)
    let mut rem = (mask as u16) << 10;
    for i in (10..=14).rev() {
        if (rem & (1 << i)) != 0 {
            rem ^= 0x537 << (i - 10);
        }
    }
    (((mask as u16) << 10) | rem) ^ 0x5412
}

struct Matrix {
    size: usize,
    modules: Vec<bool>,
    is_func: Vec<bool>,
}

impl Matrix {
    fn new(size: usize) -> Self {
        Self {
            size,
            modules: vec![false; size * size],
            is_func: vec![false; size * size],
        }
    }

    fn set_func(&mut self, r: isize, c: isize, dark: bool) {
        if r >= 0 && c >= 0 && (r as usize) < self.size && (c as usize) < self.size {
            let idx = (r as usize) * self.size + (c as usize);
            self.modules[idx] = dark;
            self.is_func[idx] = true;
        }
    }

    fn place_finder(&mut self, r: isize, c: isize) {
        for dy in -1..=7 {
            for dx in -1..=7 {
                let dark = if !(0..=6).contains(&dx) || !(0..=6).contains(&dy) {
                    false
                } else {
                    dx == 0 || dx == 6 || dy == 0 || dy == 6 || ((2..=4).contains(&dx) && (2..=4).contains(&dy))
                };
                self.set_func(r + dy, c + dx, dark);
            }
        }
    }

    fn place_alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let r = (cy as isize + dy) as usize;
                let c = (cx as isize + dx) as usize;
                if self.is_func[r * self.size + c] {
                    return;
                }
            }
        }
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let dark = dx.abs() == 2 || dy.abs() == 2 || (dx == 0 && dy == 0);
                self.set_func(cy as isize + dy, cx as isize + dx, dark);
            }
        }
    }

    fn draw_function_modules(&mut self, align: &[usize]) {
        let s = self.size as isize;
        self.place_finder(0, 0);
        self.place_finder(0, s - 7);
        self.place_finder(s - 7, 0);

        // Timing patterns
        for i in 8..(self.size - 8) {
            let dark = (i % 2) == 0;
            self.set_func(6, i as isize, dark);
            self.set_func(i as isize, 6, dark);
        }

        // Alignment patterns
        for &cy in align {
            for &cx in align {
                self.place_alignment(cx, cy);
            }
        }

        // Reserve format info strips + dark module
        for i in 0..9 {
            if i != 6 {
                self.set_func(8, i as isize, false);
                self.set_func(i as isize, 8, false);
            }
        }
        for i in 0..8 {
            self.set_func(8, s - 1 - i as isize, false);
            if i < 7 {
                self.set_func(s - 1 - i as isize, 8, false);
            }
        }
        self.set_func(s - 8, 8, true);
    }

    fn draw_codewords(&mut self, bytes: &[u8]) {
        let mut bit_idx = 0usize;
        let total_bits = bytes.len() * 8;
        let mut right = self.size as isize - 1;
        let mut up = true;

        while right >= 1 {
            if right == 6 {
                right -= 1;
            }
            for step in 0..self.size {
                let r = if up { self.size - 1 - step } else { step };
                for dx in 0..2 {
                    let c = (right - dx as isize) as usize;
                    let idx = r * self.size + c;
                    if !self.is_func[idx] {
                        let bit = if bit_idx < total_bits {
                            (bytes[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1 != 0
                        } else {
                            false
                        };
                        self.modules[idx] = bit;
                        bit_idx += 1;
                    }
                }
            }
            up = !up;
            right -= 2;
        }
    }

    fn apply_mask_and_format(&mut self, mask: u8) {
        for r in 0..self.size {
            for c in 0..self.size {
                let idx = r * self.size + c;
                if self.is_func[idx] {
                    continue;
                }
                let invert = match mask {
                    0 => (r + c) % 2 == 0,
                    1 => r % 2 == 0,
                    2 => c % 3 == 0,
                    3 => (r + c) % 3 == 0,
                    4 => ((r / 2) + (c / 3)) % 2 == 0,
                    5 => (r * c) % 2 + (r * c) % 3 == 0,
                    6 => (((r * c) % 2) + ((r * c) % 3)) % 2 == 0,
                    7 => (((r + c) % 2) + ((r * c) % 3)) % 2 == 0,
                    _ => false,
                };
                if invert {
                    self.modules[idx] = !self.modules[idx];
                }
            }
        }

        let fmt = format_bits_level_m(mask);
        let s = self.size;
        for i in 0..15 {
            let bit = ((fmt >> i) & 1) != 0;
            // Around top-left
            if i < 6 {
                self.modules[8 * s + i] = bit;
            } else if i < 8 {
                self.modules[8 * s + (i + 1)] = bit;
            } else {
                self.modules[(14 - i) * s + 8] = bit;
            }
            // Top-right & bottom-left
            if i < 8 {
                self.modules[8 * s + (s - 1 - i)] = bit;
            } else {
                self.modules[(s - 15 + i) * s + 8] = bit;
            }
        }
    }

    fn penalty(&self) -> usize {
        let s = self.size;
        let mut score = 0usize;
        for r in 0..s {
            let mut run = 1usize;
            for c in 1..s {
                if self.modules[r * s + c] == self.modules[r * s + c - 1] {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += 3 + (run - 5);
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += 3 + (run - 5);
            }
        }
        for c in 0..s {
            let mut run = 1usize;
            for r in 1..s {
                if self.modules[r * s + c] == self.modules[(r - 1) * s + c] {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += 3 + (run - 5);
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += 3 + (run - 5);
            }
        }
        for r in 0..(s - 1) {
            for c in 0..(s - 1) {
                let m = self.modules[r * s + c];
                if m == self.modules[r * s + c + 1]
                    && m == self.modules[(r + 1) * s + c]
                    && m == self.modules[(r + 1) * s + c + 1]
                {
                    score += 3;
                }
            }
        }
        score
    }
}

pub fn encode_qr_matrix(text: &str) -> Option<(usize, Vec<bool>)> {
    let data = text.as_bytes();
    let spec = SPECS.iter().find(|s| data.len() <= s.max_bytes)?;

    let total_data = spec.block_data * spec.blocks;
    let mut bits = Vec::with_capacity(total_data);

    // Byte mode header (0100) + 8-bit length + payload + 4-bit terminator
    let mut acc: u32 = 0;
    let mut nbits: u8 = 0;
    let mut push_bits = |val: u32, count: u8, out: &mut Vec<u8>| {
        acc = (acc << count) | (val & ((1u32 << count) - 1));
        nbits += count;
        while nbits >= 8 {
            nbits -= 8;
            out.push(((acc >> nbits) & 0xFF) as u8);
        }
    };

    push_bits(0b0100, 4, &mut bits);
    push_bits(data.len() as u32, 8, &mut bits);
    for &b in data {
        push_bits(b as u32, 8, &mut bits);
    }
    push_bits(0, 4, &mut bits);
    if nbits > 0 {
        bits.push(((acc << (8 - nbits)) & 0xFF) as u8);
    }

    let mut pad = 0usize;
    while bits.len() < total_data {
        bits.push(if pad.is_multiple_of(2) { 0xEC } else { 0x11 });
        pad += 1;
    }

    // Build interleaved data + RS ECC blocks
    let mut all_codewords = Vec::with_capacity(total_data + spec.ec_per_block * spec.blocks);
    if spec.blocks == 1 {
        let ecc = rs_remainder(&bits, spec.ec_per_block);
        all_codewords.extend_from_slice(&bits);
        all_codewords.extend_from_slice(&ecc);
    } else {
        let b0 = &bits[..spec.block_data];
        let b1 = &bits[spec.block_data..];
        let e0 = rs_remainder(b0, spec.ec_per_block);
        let e1 = rs_remainder(b1, spec.ec_per_block);
        for i in 0..spec.block_data {
            all_codewords.push(b0[i]);
            all_codewords.push(b1[i]);
        }
        for i in 0..spec.ec_per_block {
            all_codewords.push(e0[i]);
            all_codewords.push(e1[i]);
        }
    }

    let mut best_mask = 0u8;
    let mut best_score = usize::MAX;
    let mut best_modules = Vec::new();

    for mask in 0..8u8 {
        let mut m = Matrix::new(spec.size);
        m.draw_function_modules(spec.align);
        m.draw_codewords(&all_codewords);
        m.apply_mask_and_format(mask);
        let p = m.penalty();
        if p < best_score {
            best_score = p;
            best_mask = mask;
            best_modules = m.modules;
        }
    }
    let _ = best_mask;
    Some((spec.size, best_modules))
}

pub fn encode_qr_svg(text: &str) -> Option<String> {
    let (size, modules) = encode_qr_matrix(text)?;
    let quiet = 2usize;
    let total = size + quiet * 2;
    let mut path = String::with_capacity(size * size * 10);
    for r in 0..size {
        for c in 0..size {
            if modules[r * size + c] {
                use std::fmt::Write;
                let _ = write!(path, "M{},{}h1v1h-1z", c + quiet, r + quiet);
            }
        }
    }
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#FFFFFF"/><path d="{path}" fill="#090B0E"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_lan_url_as_valid_qr_svg_with_finders() {
        let url = "http://192.168.1.42:7420";
        let (size, mods) = encode_qr_matrix(url).expect("qr matrix");
        assert_eq!(size, 25); // Version 2 (25x25) for 24 bytes @ ECC-M
        // Top-left finder center (3, 3) and outer corner (0, 0) must be dark
        assert!(mods[0]);
        assert!(mods[3 * size + 3]);
        // Separator just outside top-left finder (0, 7) must be light
        assert!(!mods[7]);
        // Fixed dark module at (size - 8, 8)
        assert!(mods[(size - 8) * size + 8]);

        let svg = encode_qr_svg(url).expect("qr svg");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("viewBox=\"0 0 29 29\""));
        assert!(svg.contains("fill=\"#090B0E\""));
    }

    #[test]
    fn format_info_matches_iso_18004_level_m_constants() {
        assert_eq!(format_bits_level_m(0), 0x5412);
        assert_eq!(format_bits_level_m(1), 0x5125);
    }
}
