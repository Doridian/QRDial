//! Dense GF(2) linear system solver (Gauss-Jordan; elimination is rayon-parallel with the `parallel` feature).
#[cfg(feature = "parallel")]
use rayon::prelude::*;

#[derive(Clone)]
pub struct Row { pub bits: Vec<u64>, pub rhs: bool }

impl Row {
    pub fn new(n: usize) -> Row { Row { bits: vec![0; n.div_ceil(64)], rhs: false } }
    #[inline] pub fn toggle(&mut self, i: usize) { self.bits[i >> 6] ^= 1 << (i & 63); }
    pub fn is_zero(&self) -> bool { self.bits.iter().all(|&w| w == 0) }
}

pub struct Solution { pub rank: usize, pub nvars: usize, pub values: Vec<bool> }

/// Solve; free variables are filled from `free_value`. On inconsistency returns Err((rank, contradictions)).
pub fn solve(mut rows: Vec<Row>, nvars: usize, mut free_value: impl FnMut(usize) -> bool) -> Result<Solution, (usize, usize)> {
    let trivial_bad = rows.iter().filter(|r| r.is_zero() && r.rhs).count();
    rows.retain(|r| !r.is_zero());
    if rows.is_empty() { rows.push(Row::new(nvars)); }
    let mut pivots: Vec<(usize, usize)> = Vec::new(); // (row, col)
    let mut r = 0;
    for col in 0..nvars {
        if r == rows.len() { break; }
        let w = col >> 6;
        let m = 1u64 << (col & 63);
        let Some(p) = (r..rows.len()).find(|&i| rows[i].bits[w] & m != 0) else { continue };
        rows.swap(r, p);
        let piv = rows[r].clone();
        let eliminate = |(i, row): (usize, &mut Row)| {
            if i != r && row.bits[w] & m != 0 {
                for (a, b) in row.bits.iter_mut().zip(piv.bits.iter()) { *a ^= *b; }
                row.rhs ^= piv.rhs;
            }
        };
        // threads only pay off on big systems; small ones are faster serially
        #[cfg(feature = "parallel")]
        if rows.len() * piv.bits.len() > 1 << 16 { rows.par_iter_mut().enumerate().for_each(eliminate); } else { rows.iter_mut().enumerate().for_each(eliminate); }
        #[cfg(not(feature = "parallel"))]
        rows.iter_mut().enumerate().for_each(eliminate);
        pivots.push((r, col));
        r += 1;
    }
    // inconsistency: remaining rows are zero; any rhs=1 -> fail
    let bad = rows[r..].iter().filter(|row| row.rhs).count() + trivial_bad;
    if bad > 0 { return Err((pivots.len(), bad)); }
    let mut is_pivot = vec![false; nvars];
    for &(_, c) in &pivots { is_pivot[c] = true; }
    let mut values = vec![false; nvars];
    let mut packed = vec![0u64; nvars.div_ceil(64)];
    for i in 0..nvars {
        if !is_pivot[i] {
            values[i] = free_value(i);
            if values[i] { packed[i >> 6] |= 1 << (i & 63); }
        }
    }
    for &(ri, c) in &pivots {
        let row = &rows[ri];
        let par = row.bits.iter().zip(packed.iter()).map(|(a, b)| (a & b).count_ones()).sum::<u32>() & 1 == 1;
        values[c] = row.rhs ^ par;
    }
    Ok(Solution { rank: pivots.len(), nvars, values })
}
