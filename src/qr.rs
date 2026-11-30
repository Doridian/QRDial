//! Minimal QR Code model 2 machinery: function patterns, zigzag placement,
//! block structure, Reed-Solomon, masks, and segment encoding.
//! Tables and conventions follow Nayuki's qrcodegen (MIT).

pub const ECC_CODEWORDS_PER_BLOCK: [[i8; 41]; 4] = [
    [-1, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30], // L
    [-1, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28], // M
    [-1, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30], // Q
    [-1, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30], // H
];
pub const NUM_ERROR_CORRECTION_BLOCKS: [[i8; 41]; 4] = [
    [-1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
    [-1, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
    [-1, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68],
    [-1, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ecl { L = 0, M = 1, Q = 2, H = 3 }

impl Ecl {
    pub fn parse(c: char) -> Option<Ecl> {
        match c.to_ascii_uppercase() { 'L' => Some(Ecl::L), 'M' => Some(Ecl::M), 'Q' => Some(Ecl::Q), 'H' => Some(Ecl::H), _ => None }
    }
    fn format_bits(self) -> u32 { match self { Ecl::L => 1, Ecl::M => 0, Ecl::Q => 3, Ecl::H => 2 } }
}

/// Codeword location inside the block structure.
#[derive(Clone, Copy, Debug)]
pub enum Cw { Data { global: usize }, Ecc { block: usize, idx: usize } }

#[allow(dead_code)]
pub struct Layout {
    pub version: u8,
    pub size: usize,
    pub ecl: Ecl,
    pub mask: u8,
    /// Function-module value per cell (index y*size+x), None for data area.
    pub func: Vec<Option<bool>>,
    /// Non-function cells in zigzag order (includes remainder bits at the end).
    pub zigzag: Vec<usize>,
    pub num_codewords: usize,
    pub ecc_len: usize,
    /// data length of each block
    pub block_data_len: Vec<usize>,
    /// final (interleaved) codeword index -> location
    pub cw_map: Vec<Cw>,
}

pub fn alignment_positions(ver: u8, size: usize) -> Vec<usize> {
    if ver == 1 { return vec![]; }
    let v = ver as i32;
    let numalign = v / 7 + 2;
    let step = if ver == 32 { 26 } else { (v * 4 + numalign * 2 + 1) / (numalign * 2 - 2) * 2 };
    let mut r: Vec<usize> = (0..numalign - 1).map(|i| (size as i32 - 7 - i * step) as usize).collect();
    r.push(6);
    r.reverse();
    r
}

pub fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    let (x, y) = (x as i64, y as i64);
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => (x / 3 + y / 2) % 2 == 0,
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3) % 2 == 0,
        7 => ((x + y) % 2 + x * y % 3) % 2 == 0,
        _ => unreachable!(),
    }
}

impl Layout {
    pub fn new(version: u8, ecl: Ecl, mask: u8) -> Layout {
        let size = 17 + 4 * version as usize;
        let mut func: Vec<Option<bool>> = vec![None; size * size];
        let set = |x: i64, y: i64, v: bool, func: &mut Vec<Option<bool>>| {
            if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                func[y as usize * size + x as usize] = Some(v);
            }
        };
        let s = size as i64;
        // timing
        for i in 0..s {
            set(6, i, i % 2 == 0, &mut func);
            set(i, 6, i % 2 == 0, &mut func);
        }
        // finders (+separators)
        for &(cx, cy) in &[(3i64, 3i64), (s - 4, 3), (3, s - 4)] {
            for dy in -4..=4i64 {
                for dx in -4..=4i64 {
                    let d = dx.abs().max(dy.abs());
                    set(cx + dx, cy + dy, d != 2 && d != 4, &mut func);
                }
            }
        }
        // alignment
        let al = alignment_positions(version, size);
        let n = al.len();
        for i in 0..n {
            for j in 0..n {
                if (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0) { continue; }
                for dy in -2..=2i64 {
                    for dx in -2..=2i64 {
                        set(al[i] as i64 + dx, al[j] as i64 + dy, dx.abs().max(dy.abs()) != 1, &mut func);
                    }
                }
            }
        }
        // format
        let data = ecl.format_bits() << 3 | mask as u32;
        let mut rem = data;
        for _ in 0..10 { rem = (rem << 1) ^ ((rem >> 9) * 0x537); }
        let bits = (data << 10 | rem) ^ 0x5412;
        let gb = |i: i64| (bits >> i) & 1 == 1;
        for i in 0..6 { set(8, i, gb(i), &mut func); }
        set(8, 7, gb(6), &mut func);
        set(8, 8, gb(7), &mut func);
        set(7, 8, gb(8), &mut func);
        for i in 9..15 { set(14 - i, 8, gb(i), &mut func); }
        for i in 0..8 { set(s - 1 - i, 8, gb(i), &mut func); }
        for i in 8..15 { set(8, s - 15 + i, gb(i), &mut func); }
        set(8, s - 8, true, &mut func);
        // version
        if version >= 7 {
            let d = version as u32;
            let mut rem = d;
            for _ in 0..12 { rem = (rem << 1) ^ ((rem >> 11) * 0x1F25); }
            let vb = d << 12 | rem;
            for i in 0..18i64 {
                let bit = (vb >> i) & 1 == 1;
                let a = s - 11 + i % 3;
                let b = i / 3;
                set(a, b, bit, &mut func);
                set(b, a, bit, &mut func);
            }
        }
        // zigzag
        let mut zigzag = Vec::new();
        let mut right = s - 1;
        while right >= 1 {
            if right == 6 { right = 5; }
            for vert in 0..s {
                for j in 0..2 {
                    let x = right - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { s - 1 - vert } else { vert };
                    let idx = (y * s + x) as usize;
                    if func[idx].is_none() { zigzag.push(idx); }
                }
            }
            right -= 2;
        }
        let num_codewords = zigzag.len() / 8;
        let v = version as usize;
        let e = ecl as usize;
        let numblocks = NUM_ERROR_CORRECTION_BLOCKS[e][v] as usize;
        let ecc_len = ECC_CODEWORDS_PER_BLOCK[e][v] as usize;
        let numshort = numblocks - num_codewords % numblocks;
        let shortlen = num_codewords / numblocks;
        let block_data_len: Vec<usize> = (0..numblocks).map(|i| shortlen - ecc_len + (i >= numshort) as usize).collect();
        let mut offsets = vec![0usize; numblocks];
        for i in 1..numblocks { offsets[i] = offsets[i - 1] + block_data_len[i - 1]; }
        let ecc_start = shortlen - ecc_len + 1;
        let mut cw_map = Vec::with_capacity(num_codewords);
        for i in 0..=shortlen {
            for j in 0..numblocks {
                if i != shortlen - ecc_len || j >= numshort {
                    if i < block_data_len[j] {
                        cw_map.push(Cw::Data { global: offsets[j] + i });
                    } else {
                        cw_map.push(Cw::Ecc { block: j, idx: i - ecc_start });
                    }
                }
            }
        }
        assert_eq!(cw_map.len(), num_codewords);
        Layout { version, size, ecl, mask, func, zigzag, num_codewords, ecc_len, block_data_len, cw_map }
    }

    pub fn num_data_codewords(&self) -> usize { self.block_data_len.iter().sum() }
    pub fn block_offset(&self, b: usize) -> usize { self.block_data_len[..b].iter().sum() }
}

// ---------- Reed-Solomon over GF(256)/0x11D ----------
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u8 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x1D);
        z ^= ((y >> i) & 1) * x;
    }
    z
}
pub fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree - 1];
    result.push(1);
    let mut root: u8 = 1;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < result.len() { result[j] ^= result[j + 1]; }
        }
        root = gf_mul(root, 0x02);
    }
    result
}
pub fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for b in data {
        let factor = b ^ result.remove(0);
        result.push(0);
        for (x, &y) in result.iter_mut().zip(divisor.iter()) { *x ^= gf_mul(y, factor); }
    }
    result
}
