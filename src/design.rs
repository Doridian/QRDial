//! Geometry, the joint solve over all states, and the physical parts (SVG / raster output).

use crate::gf2;
use crate::plan;
use crate::qr::{self, Cw, Ecl, Layout};
use rand::{RngExt, SeedableRng};
use std::fmt::Write as _;
use std::str::FromStr;
use web_time::{Duration, Instant};

/// How the moving part is cut out of the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Round disk that spins inside the ring (needs detents).
    Circle,
    /// Square plug with notched corners: lift it out, turn it, drop it back in.
    Plug,
}

impl FromStr for Shape {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "circle" => Ok(Shape::Circle),
            "plug" => Ok(Shape::Plug),
            _ => Err(format!("unknown shape {s:?} (expected circle or plug)")),
        }
    }
}

/// Colour that modules cut through by the seam are pinned to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seam { Dark, Light, Free }

impl FromStr for Seam {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "dark" => Ok(Seam::Dark),
            "light" => Ok(Seam::Light),
            "free" => Ok(Seam::Free),
            _ => Err(format!("unknown seam {s:?} (expected dark, light or free)")),
        }
    }
}

impl Seam {
    /// Grey level the cut shows as in previews / verification renders.
    pub fn default_gap_shade(self) -> u8 { if self == Seam::Light { 230 } else { 40 } }
}

/// Everything that controls a design. See the CLI help for details on each field.
#[derive(Clone, Debug)]
pub struct Options {
    pub msgs: Vec<String>,
    /// Disk rotation (0..4, in 90° clockwise steps) each message maps to. None = default spread.
    pub rots: Option<Vec<usize>>,
    pub version: Option<u8>,
    pub ecl: Ecl,
    pub mask: Option<u8>,
    pub radius: Option<f64>,
    pub shape: Shape,
    pub notch: Option<usize>,
    pub seam: Seam,
    pub gap: f64,
    pub outer: Option<f64>,
    pub seed: u64,
    pub spend_ec: Option<usize>,
    pub time_limit: f64,
    pub budget: usize,
    pub kanji_filler: bool,
    /// Gray level of the seam gap when rendering a candidate for the decode check. None = the seam's default.
    pub gap_shade: Option<u8>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            msgs: vec![], rots: None, version: None, ecl: Ecl::L, mask: None, radius: None, shape: Shape::Circle,
            notch: None, seam: Seam::Dark, gap: 0.15, outer: None, seed: 1, spend_ec: None, time_limit: 2.0,
            budget: 50_000, kanji_filler: false, gap_shade: None,
        }
    }
}

pub fn default_rots(n: usize) -> Option<Vec<usize>> {
    match n { 1 => Some(vec![0]), 2 => Some(vec![0, 2]), 3 => Some(vec![0, 1, 2]), 4 => Some(vec![0, 1, 2, 3]), _ => None }
}

impl Options {
    /// Rotation per message, validated.
    pub fn rotations(&self) -> Result<Vec<usize>, String> {
        let rots = match &self.rots {
            Some(r) => r.clone(),
            None => default_rots(self.msgs.len()).ok_or("give 1 to 4 messages")?,
        };
        if rots.len() != self.msgs.len() { return Err("need exactly one rotation per message".into()); }
        if rots.iter().any(|&r| r > 3) { return Err("rotations are 0..3 (quarter turns)".into()); }
        for (i, r) in rots.iter().enumerate() {
            if rots[..i].contains(r) { return Err(format!("two messages share rotation {r}")); }
        }
        Ok(rots)
    }

    fn validate(&self) -> Result<Vec<usize>, String> {
        if self.msgs.is_empty() || self.msgs.len() > 4 { return Err("give 1 to 4 messages".into()); }
        if let Some(i) = self.msgs.iter().position(|m| m.is_empty()) { return Err(format!("message {} is empty", i + 1)); }
        if let Some(v) = self.version { if !(1..=40).contains(&v) { return Err("version must be 1..40".into()); } }
        if let Some(m) = self.mask { if m > 7 { return Err("mask must be 0..7".into()); } }
        if !(self.gap >= 0.0 && self.gap < 2.0) { return Err("gap must be between 0 and 2 modules".into()); }
        if !(self.time_limit > 0.0) { return Err("time limit must be positive".into()); }
        self.rotations()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class { Ring, Disk, Seam }

/// Split of the module grid into ring / disk / seam, plus the physical outline.
pub struct Geo {
    pub size: usize,
    /// centre, in modules
    pub c: f64,
    /// seam radius (circle only)
    pub r: f64,
    pub gap: f64,
    /// outer radius of the ring
    pub outer: f64,
    pub class: Vec<Class>,
    pub orbit: Vec<usize>,
    /// corner notch size, for the plug shape
    pub plug: Option<usize>,
}

fn cell_dists(x: usize, y: usize, c: f64) -> (f64, f64) {
    let (x0, y0, x1, y1) = (x as f64, y as f64, x as f64 + 1.0, y as f64 + 1.0);
    let nx = c.clamp(x0, x1) - c;
    let ny = c.clamp(y0, y1) - c;
    let fx = (x0 - c).abs().max((x1 - c).abs());
    let fy = (y0 - c).abs().max((y1 - c).abs());
    ((nx * nx + ny * ny).sqrt(), (fx * fx + fy * fy).sqrt())
}

fn rot_cw(p: usize, size: usize) -> usize { let (x, y) = (p % size, p / size); x * size + (size - 1 - y) }
fn rot_ccw(p: usize, size: usize) -> usize { let (x, y) = (p % size, p / size); (size - 1 - x) * size + y }

/// Cells that must stay on the (fixed) ring so every state shares them.
fn must_ring(x: usize, y: usize, size: usize, version: u8, finder_only: bool) -> bool {
    let s = size;
    let finder = (x < 8 && y < 8) || (x >= s - 8 && y < 8) || (x < 8 && y >= s - 8);
    let format = (y == 8 && (x <= 8 || x >= s - 8)) || (x == 8 && (y <= 8 || y >= s - 8));
    let ver = version >= 7 && ((x >= s - 11 && x < s - 8 && y < 6) || (y >= s - 11 && y < s - 8 && x < 6));
    let br_align = version >= 2 && x >= s - 9 && x <= s - 5 && y >= s - 9 && y <= s - 5;
    finder || (!finder_only && (format || ver || br_align))
}

fn max_radius(size: usize, version: u8, gap: f64, finder_only: bool) -> f64 {
    let c = size as f64 / 2.0;
    let mut m = f64::INFINITY;
    for y in 0..size { for x in 0..size {
        if must_ring(x, y, size, version, finder_only) { m = m.min(cell_dists(x, y, c).0); }
    }}
    m - gap / 2.0 - 0.02
}

/// Classify the cells of a `size`×`size` code: circle seam of radius `r` (modules), or `plug` corner notches.
pub fn build_geo(size: usize, r: f64, gap: f64, outer: f64, plug: Option<usize>) -> Geo {
    let c = size as f64 / 2.0;
    let mut class = vec![Class::Disk; size * size];
    for y in 0..size { for x in 0..size {
        class[y * size + x] = match plug {
            Some(n) => if (x < n || x >= size - n) && (y < n || y >= size - n) { Class::Ring } else { Class::Disk },
            None => {
                let (dmin, dmax) = cell_dists(x, y, c);
                if dmax <= r - gap / 2.0 { Class::Disk } else if dmin >= r + gap / 2.0 { Class::Ring } else { Class::Seam }
            }
        };
    }}
    // orbit id = min index over rotation orbit
    let orbit = (0..size * size).map(|p| {
        let mut q = p; let mut m = p;
        for _ in 0..3 { q = rot_cw(q, size); m = m.min(q); }
        m
    }).collect();
    Geo { size, c, r, gap, outer, class, orbit, plug }
}

/// Variable feeding reading-grid cell p when the disk is rotated k*90° clockwise.
/// Variable ids: ring cells and seam orbits use their cell index in [0, n),
/// disk cells use n + canonical disk cell index.
fn src(g: &Geo, k: usize, p: usize) -> usize {
    let n = g.size * g.size;
    match g.class[p] {
        Class::Ring => p,
        Class::Seam => g.orbit[p],
        Class::Disk => { let mut q = p; for _ in 0..k { q = rot_ccw(q, g.size); } n + q }
    }
}

pub struct Design {
    pub layout: Layout,
    pub geo: Geo,
    val: Vec<bool>,
    pub rank: usize,
    pub nfree_vars: usize,
    pub neq: usize,
    msg_bits: Vec<Vec<bool>>,
    pub filler_bits: usize,
    /// EC codewords per block deliberately left wrong
    pub spend: usize,
}

#[allow(clippy::too_many_arguments)]
fn try_design(o: &Options, msgs: &[Vec<u8>], rots: &[usize], version: u8, mask: u8, r: f64, outer: f64, spends: &[usize], plug: Option<usize>) -> Result<Design, String> {
    let layout = Layout::new(version, o.ecl, mask);
    let size = layout.size;
    let n = size * size;
    let geo = build_geo(size, r, o.gap, outer, plug);
    let nvar = 2 * n;
    // fixed (function) values
    let mut fixed: Vec<Option<bool>> = vec![None; nvar];
    for &k in rots {
        for p in 0..n {
            if let Some(v) = layout.func[p] {
                let var = src(&geo, k, p);
                match fixed[var] {
                    Some(f) if f != v => return Err(format!("function-pattern conflict at cell ({},{}) for rotation {}", p % size, p / size, k)),
                    _ => fixed[var] = Some(v),
                }
            }
        }
    }
    // modules straddling the circular seam: pin them to the colour the cut will read as
    if o.seam != Seam::Free {
        let want = o.seam == Seam::Dark;
        for p in 0..n {
            let (cx, cy) = ((p % size) as f64 + 0.5 - geo.c, (p / size) as f64 + 0.5 - geo.c);
            let center_in_cut = ((cx * cx + cy * cy).sqrt() - geo.r).abs() < geo.gap / 2.0 + 0.2;
            if geo.class[p] == Class::Seam && center_in_cut {
                let v = geo.orbit[p];
                if fixed[v].is_none() { fixed[v] = Some(want); } // function modules on the seam keep their colour
            }
        }
    }
    // which vars are used at all
    let mut used = vec![false; nvar];
    for &k in rots { for p in 0..n { used[src(&geo, k, p)] = true; } }
    // also every physical cell should get a value even if unused by these rotations
    for p in 0..n { used[p] = used[p] || geo.class[p] == Class::Ring; used[n + p] = used[n + p] || geo.class[p] == Class::Disk; }
    // RS generator matrices per distinct data length
    let ecc_len = layout.ecc_len;
    let div = qr::rs_divisor(ecc_len);
    let mut gen_cache: std::collections::HashMap<usize, Vec<Vec<bool>>> = Default::default();
    for &dl in &layout.block_data_len {
        gen_cache.entry(dl).or_insert_with(|| {
            (0..dl * 8).map(|s| {
                let mut d = vec![0u8; dl];
                d[s / 8] = 0x80 >> (s % 8);
                let e = qr::rs_remainder(&d, &div);
                (0..ecc_len * 8).map(|t| e[t / 8] & (0x80 >> (t % 8)) != 0).collect()
            }).collect()
        });
    }

    let cap_bits = layout.num_data_codewords() * 8;
    // data bit -> cell
    let mut data_cell = vec![0usize; cap_bits];
    for i in 0..layout.num_codewords * 8 {
        if let Cw::Data { global } = layout.cw_map[i / 8] { data_cell[global * 8 + i % 8] = layout.zigzag[i]; }
    }
    let ctx = plan::Ctx {
        ver: version,
        cap: cap_bits,
        shared: data_cell.iter().map(|&p| geo.class[p] != Class::Disk).collect(),
        var: rots.iter().map(|&k| data_cell.iter().map(|&p| src(&geo, k, p)).collect()).collect(),
        mask: data_cell.iter().map(|&p| qr::mask_bit(mask, p % size, p / size)).collect(),
        fillers: plan::fillers(version, o.kanji_filler),
    };
    let (streams, pstats) = plan::plan(&ctx, msgs, &mut fixed, o.budget, Duration::from_secs_f64(o.time_limit)).map_err(|e| format!("planner: {e}"))?;
    // re-index free variables now that message bits are pinned
    let mut free_idx = vec![usize::MAX; nvar];
    let mut nfree = 0;
    for v in 0..nvar { if used[v] && fixed[v].is_none() { free_idx[v] = nfree; nfree += 1; } }
    let mut last_err = String::from("no spend levels");
    for &spend in spends {
        // choose EC codewords to sacrifice: the most ring/seam-heavy ones in each block
        let mut skip = vec![vec![false; ecc_len]; layout.block_data_len.len()];
        if spend > 0 {
            let mut score = vec![vec![0usize; ecc_len]; layout.block_data_len.len()];
            for i in 0..layout.num_codewords * 8 {
                if let Cw::Ecc { block, idx } = layout.cw_map[i / 8] { if geo.class[layout.zigzag[i]] != Class::Disk { score[block][idx] += 1; } }
            }
            for (b, sk) in skip.iter_mut().enumerate() {
                let mut order: Vec<usize> = (0..ecc_len).collect();
                order.sort_by_key(|&e| std::cmp::Reverse(score[b][e]));
                for &e in order.iter().take(spend.min(ecc_len / 2)) { sk[e] = true; }
            }
        }
        let mut rows = Vec::new();
        for &k in rots.iter() {
            let nb = layout.block_data_len.len();
            let mut data_expr = vec![(0usize, false); cap_bits];
            let mut ecc_expr = vec![vec![(0usize, false); ecc_len * 8]; nb];
            for i in 0..layout.num_codewords * 8 {
                let p = layout.zigzag[i];
                let e = (src(&geo, k, p), qr::mask_bit(mask, p % size, p / size));
                match layout.cw_map[i / 8] {
                    Cw::Data { global } => data_expr[global * 8 + i % 8] = e,
                    Cw::Ecc { block, idx } => ecc_expr[block][idx * 8 + i % 8] = e,
                }
            }
            let add_term = |row: &mut gf2::Row, (var, c): (usize, bool)| {
                row.rhs ^= c;
                match fixed[var] { Some(f) => row.rhs ^= f, None => row.toggle(free_idx[var]) }
            };
            for b in 0..nb {
                let off = layout.block_offset(b) * 8;
                let gm = &gen_cache[&layout.block_data_len[b]];
                for t in 0..ecc_len * 8 {
                    if skip[b][t / 8] { continue; }
                    let mut row = gf2::Row::new(nfree);
                    add_term(&mut row, ecc_expr[b][t]);
                    for (s, col) in gm.iter().enumerate() { if col[t] { add_term(&mut row, data_expr[off + s]); } }
                    rows.push(row);
                }
            }
        }
        let neq = rows.len();
        let mut rng = rand::rngs::StdRng::seed_from_u64(o.seed);
        let sol = match gf2::solve(rows, nfree, |_| rng.random_bool(0.5)) {
            Ok(sol) => sol,
            Err((rank, bad)) => { last_err = format!("system inconsistent at spend {spend} ({neq} equations, rank {rank}, {bad} contradictions, {nfree} free modules)"); continue; }
        };
        let val: Vec<bool> = (0..nvar).map(|v| match fixed[v] { Some(f) => f, None if free_idx[v] != usize::MAX => sol.values[free_idx[v]], None => false }).collect();
        return Ok(Design { layout, geo, val, rank: sol.rank, nfree_vars: sol.nvars, neq, msg_bits: streams, filler_bits: pstats.filler_bits, spend });
    }
    Err(last_err)
}

/// Progress reported while searching.
pub enum Event<'a> {
    /// About to try this version (with the given number of version/mask/radius combinations).
    Version { version: u8, attempts: usize },
    /// One attempt failed (only interesting in verbose mode).
    AttemptFailed { version: u8, radius: f64, mask: u8, reason: &'a str },
    /// No combination worked for this version.
    VersionFailed { version: u8 },
    /// Version skipped without trying (too small / alignment layout not symmetric).
    VersionSkipped { version: u8, reason: &'a str },
    Solved { version: u8, mask: u8, seconds: f64 },
}

/// A finished design: the solve result plus the message/rotation assignment it was made for.
pub struct Solved {
    pub design: Design,
    pub msgs: Vec<String>,
    pub rots: Vec<usize>,
    pub seam: Seam,
}

/// Search versions/masks/radii for the smallest design that works.
pub fn solve(o: &Options, progress: &mut dyn FnMut(Event)) -> Result<Solved, String> {
    let rots = o.validate()?;
    let msgs: Vec<Vec<u8>> = o.msgs.iter().map(|m| m.as_bytes().to_vec()).collect();
    let versions: Vec<u8> = match o.version { Some(v) => vec![v], None => (1..=40).collect() };
    let masks: Vec<u8> = match o.mask { Some(m) => vec![m], None => (0..8).collect() };
    let mut render_failed = false;
    for &v in &versions {
        // cheap pre-filter: equations vs. modules
        let l = Layout::new(v, o.ecl, 0);
        let ecc_total = l.ecc_len * l.block_data_len.len();
        let msg_bytes: usize = o.msgs.iter().map(|m| m.len() * 3 / 4).sum();
        let max_spend = o.spend_ec.unwrap_or(l.ecc_len / 4).min(l.ecc_len / 2);
        let eq_bytes = rots.len() * (ecc_total - max_spend * l.block_data_len.len());
        if o.version.is_none() && eq_bytes + msg_bytes > l.num_codewords { continue; }
        let size = l.size;
        let al = qr::alignment_positions(v, size);
        if !al.iter().all(|&a| al.contains(&(size - 1 - a))) {
            progress(Event::VersionSkipped { version: v, reason: "alignment layout isn't rotation-symmetric" });
            continue;
        }
        let outer = o.outer.unwrap_or((size as f64 / 2.0) * 2f64.sqrt() + 2.5);
        let plug = match o.shape {
            Shape::Plug => {
                let n = o.notch.unwrap_or(if v >= 7 { 11 } else { 9 });
                if n < 8 || 2 * n >= size {
                    progress(Event::VersionSkipped { version: v, reason: "notch doesn't fit this size" });
                    continue;
                }
                Some(n)
            }
            Shape::Circle => None,
        };
        // circle: try the big disk (only finders stay on the ring) first, then the conservative one
        let radii: Vec<f64> = match (o.radius, plug) {
            (_, Some(_)) => vec![0.0],
            (Some(r), None) => vec![r],
            (None, None) => vec![max_radius(size, v, o.gap, true), max_radius(size, v, o.gap, false)],
        };
        let spends: Vec<usize> = match o.spend_ec { Some(sp) => vec![sp], None => (0..=max_spend).collect() };
        progress(Event::Version { version: v, attempts: radii.len() * masks.len() });
        for &r in &radii { for &mk in &masks {
            let t = Instant::now();
            match try_design(o, &msgs, &rots, v, mk, r, outer, &spends, plug) {
                Ok(d) => {
                    let s = Solved { design: d, msgs: o.msgs.clone(), rots: rots.clone(), seam: o.seam };
                    // A valid code can still be misread once rendered (e.g. the seam line crossing the timing
                    // pattern makes the reader miscount the grid size). Only accept designs that decode.
                    if let Err(e) = s.render_check(o.gap_shade.unwrap_or(o.seam.default_gap_shade())) {
                        render_failed = true;
                        progress(Event::AttemptFailed { version: v, radius: r, mask: mk, reason: &e });
                        continue;
                    }
                    progress(Event::Solved { version: v, mask: mk, seconds: t.elapsed().as_secs_f64() });
                    return Ok(s);
                }
                Err(e) => progress(Event::AttemptFailed { version: v, radius: r, mask: mk, reason: &e }),
            }
        }}
        progress(Event::VersionFailed { version: v });
    }
    if render_failed {
        return Err("no solution found — some designs solved but didn't decode once rendered (the seam line confuses the reader); try a light seam, another radius or version, fewer/shorter/more similar messages, or the plug shape".into());
    }
    Err("no solution found — try fewer/shorter/more similar messages, EC level L, or the plug shape".into())
}

/// Cell values of the two physical parts (None = not part of that piece).
pub struct Parts { pub ring: Vec<Option<bool>>, pub disk: Vec<Option<bool>> }

/// Which output an SVG is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SvgStyle {
    /// Engraving file: black modules, red hairline cut paths, transparent elsewhere.
    Engrave,
    /// On-screen preview: white part with black modules, no cut lines.
    Preview,
}

impl Solved {
    pub fn geo(&self) -> &Geo { &self.design.geo }

    /// Module grid seen by a reader with the disk at rotation k (exact 90° steps).
    pub fn reading_grid(&self, k: usize) -> Vec<bool> {
        let d = &self.design;
        (0..d.geo.size * d.geo.size).map(|p| d.val[src(&d.geo, k, p)]).collect()
    }

    /// Internal codeword-level check of every assigned state: function patterns, RS parity, message bits.
    pub fn self_check(&self) -> Vec<(usize, Result<(), String>)> {
        self.rots.iter().zip(&self.design.msg_bits).map(|(&k, mb)| (k, self.check_state(k, mb))).collect()
    }

    fn check_state(&self, k: usize, mb: &[bool]) -> Result<(), String> {
        let l = &self.design.layout;
        let g = self.reading_grid(k);
        for p in 0..g.len() { if let Some(v) = l.func[p] { if g[p] != v { return Err(format!("function module mismatch at {p}")); } } }
        let mut data = vec![0u8; l.num_data_codewords()];
        let nb = l.block_data_len.len();
        let mut ecc = vec![vec![0u8; l.ecc_len]; nb];
        for i in 0..l.num_codewords * 8 {
            let p = l.zigzag[i];
            let bit = g[p] ^ qr::mask_bit(l.mask, p % l.size, p / l.size);
            if bit {
                match l.cw_map[i / 8] {
                    Cw::Data { global } => data[global] |= 0x80 >> (i % 8),
                    Cw::Ecc { block, idx } => ecc[block][idx] |= 0x80 >> (i % 8),
                }
            }
        }
        let div = qr::rs_divisor(l.ecc_len);
        for (b, e) in ecc.iter().enumerate() {
            let off = l.block_offset(b);
            let want = qr::rs_remainder(&data[off..off + l.block_data_len[b]], &div);
            let wrong = want.iter().zip(e).filter(|(a, b)| a != b).count();
            if wrong > self.design.spend { return Err(format!("{wrong} wrong EC codewords in block {b}")); }
        }
        for (t, &b) in mb.iter().enumerate() { if (data[t / 8] & (0x80 >> (t % 8)) != 0) != b { return Err(format!("message bit {t} wrong")); } }
        Ok(())
    }

    /// Render every assigned state at its exact position and check that the decoder reads the right message.
    pub fn render_check(&self, gap_shade: u8) -> Result<(), String> {
        for (&k, m) in self.rots.iter().zip(&self.msgs) {
            let got = decode(&self.render(k as f64 * 90.0, 8, gap_shade, true, true));
            if !got.iter().any(|s| s == m) { return Err(format!("rendered state {k} doesn't decode (read {got:?})")); }
        }
        Ok(())
    }

    pub fn parts(&self) -> Parts {
        let d = &self.design;
        let n = d.geo.size * d.geo.size;
        let mut ring = vec![None; n];
        let mut disk = vec![None; n];
        for p in 0..n {
            match d.geo.class[p] {
                Class::Ring => ring[p] = Some(d.val[p]),
                Class::Disk => disk[p] = Some(d.val[n + p]),
                Class::Seam => { let v = d.val[d.geo.orbit[p]]; ring[p] = Some(v); disk[p] = Some(v); }
            }
        }
        Parts { ring, disk }
    }

    /// Error-correction codewords per block left for real-world damage, and the total.
    pub fn ec_left(&self) -> (usize, usize) {
        let corr = self.design.layout.ecc_len / 2;
        (corr - self.design.spend.min(corr), corr)
    }

    /// Human-readable multi-line summary of the design.
    pub fn summary(&self, module_mm: f64) -> String {
        let d = &self.design;
        let g = &d.geo;
        let cnt = |c| g.class.iter().filter(|&&x| x == c).count();
        let mut s = String::new();
        let _ = writeln!(s, "version {} ({}x{}), EC level {:?}, mask {}: {} equations, rank {}, {} free modules, {} left as free choice",
            d.layout.version, g.size, g.size, d.layout.ecl, d.layout.mask, d.neq, d.rank, d.nfree_vars, d.nfree_vars - d.rank);
        let _ = writeln!(s, "identical filler bits per stream: {}", d.filler_bits);
        match g.plug {
            None => {
                let _ = writeln!(s, "seam radius {:.2} modules, gap {:.2}, outer radius {:.2}  |  ring {} / disk {} / seam {} cells", g.r, g.gap, g.outer, cnt(Class::Ring), cnt(Class::Disk), cnt(Class::Seam));
                let _ = writeln!(s, "physical size at {module_mm} mm/module: ring Ø {:.1} mm, disk Ø {:.1} mm", 2.0 * g.outer * module_mm, 2.0 * (g.r - g.gap / 2.0) * module_mm);
            }
            Some(n) => {
                let _ = writeln!(s, "plug: {s}x{s} modules with {n}x{n} corner notches  |  ring {} / plug {} cells", cnt(Class::Ring), cnt(Class::Disk), s = g.size);
                let _ = writeln!(s, "physical size at {module_mm} mm/module: ring Ø {:.1} mm, plug {:.1} mm square", 2.0 * g.outer * module_mm, g.size as f64 * module_mm);
            }
        }
        let (left, corr) = self.ec_left();
        let _ = writeln!(s, "error correction left for real-world damage: {left} of {corr} codewords per block ({} blocks){}", d.layout.block_data_len.len(),
            if d.spend > 0 { format!(" — {} spent on the design", d.spend) } else { String::new() });
        s
    }

    /// SVG of one part (ring or disk), in mm. Both parts share the same canvas so they stack.
    pub fn svg(&self, is_ring: bool, mm: f64, style: SvgStyle) -> String {
        let pt = self.parts();
        svg_part(self.geo(), if is_ring { &pt.ring } else { &pt.disk }, mm, is_ring, style)
    }

    /// Render the assembled tag with the disk rotated `angle` degrees clockwise relative to the ring.
    pub fn render(&self, angle: f64, ppm: u32, gap_shade: u8, show_ring: bool, show_disk: bool) -> Gray {
        render(self.geo(), &self.parts(), angle, ppm, gap_shade, show_ring, show_disk)
    }
}

/// 0 = disk, 1 = gap/cut, 2 = ring (at canonical, unrotated position)
fn region_of(g: &Geo, u: f64, v: f64) -> u8 {
    match g.plug {
        None => {
            let d = ((u - g.c).powi(2) + (v - g.c).powi(2)).sqrt();
            if d >= g.r + g.gap / 2.0 { 2 } else if d > g.r - g.gap / 2.0 { 1 } else { 0 }
        }
        Some(n) => {
            let inside = |u: f64, v: f64| {
                let (s, n) = (g.size as f64, n as f64);
                let inx = u >= n && u <= s - n; let iny = v >= n && v <= s - n;
                let insq = u >= 0.0 && v >= 0.0 && u <= s && v <= s;
                insq && (inx || iny)
            };
            let h = g.gap / 2.0;
            let c0 = inside(u, v);
            let near = [(h, 0.0), (-h, 0.0), (0.0, h), (0.0, -h)].iter().any(|&(du, dv)| inside(u + du, v + dv) != c0);
            if near { 1 } else if c0 { 0 } else { 2 }
        }
    }
}

/// 8-bit greyscale image, row-major.
pub struct Gray { pub width: u32, pub height: u32, pub data: Vec<u8> }

/// Render the assembled tag (see [`Solved::render`]).
pub fn render(g: &Geo, pt: &Parts, angle: f64, ppm: u32, gap_shade: u8, show_ring: bool, show_disk: bool) -> Gray {
    let margin = 3.0;
    let half = g.outer + margin;
    let w = (2.0 * half * ppm as f64).ceil() as u32;
    let (sn, cs) = (-angle).to_radians().sin_cos();
    let ss = 3;
    let mut data = Vec::with_capacity((w * w) as usize);
    for py in 0..w { for px in 0..w {
        let mut acc = 0u32;
        for sy in 0..ss { for sx in 0..ss {
            let u = (px as f64 + (sx as f64 + 0.5) / ss as f64) / ppm as f64 - half + g.c;
            let v = (py as f64 + (sy as f64 + 0.5) / ss as f64) / ppm as f64 - half + g.c;
            let (du, dv) = (u - g.c, v - g.c);
            let dist = (du * du + dv * dv).sqrt();
            let region = region_of(g, u, v);
            let shade: u8 = if dist > g.outer { 230 }
            else if region == 2 {
                if !show_ring { 255 } else if u >= 0.0 && v >= 0.0 && (u as usize) < g.size && (v as usize) < g.size {
                    if pt.ring[v as usize * g.size + u as usize] == Some(true) { 0 } else { 255 }
                } else { 255 }
            } else if region == 1 { gap_shade }
            else if !show_disk { 255 } else {
                let ru = g.c + du * cs - dv * sn;
                let rv = g.c + du * sn + dv * cs;
                let (cx, cy) = (ru.floor().clamp(0.0, g.size as f64 - 1.0) as usize, rv.floor().clamp(0.0, g.size as f64 - 1.0) as usize);
                if pt.disk[cy * g.size + cx] == Some(true) { 0 } else { 255 }
            };
            acc += shade as u32;
        }}
        data.push((acc / (ss * ss) as u32) as u8);
    }}
    Gray { width: w, height: w, data }
}

/// Decode every QR code rqrr finds in the image.
pub fn decode(img: &Gray) -> Vec<String> {
    let w = img.width as usize;
    let mut prep = rqrr::PreparedImage::prepare_from_greyscale(w, img.height as usize, |x, y| img.data[y * w + x]);
    prep.detect_grids().into_iter().filter_map(|g| g.decode().ok().map(|(_, s)| s)).collect()
}

fn circle_d(cx: f64, cy: f64, r: f64) -> String {
    format!("M{:.4},{:.4} a{r:.4},{r:.4} 0 1,0 {:.4},0 a{r:.4},{r:.4} 0 1,0 {:.4},0 Z", cx - r, cy, 2.0 * r, -2.0 * r)
}

fn svg_part(g: &Geo, cells: &[Option<bool>], mm: f64, is_ring: bool, style: SvgStyle) -> String {
    let half = g.outer + 1.0;
    let wmm = 2.0 * half * mm;
    let ctr = wmm / 2.0;
    let to = |m: f64| (m - g.c) * mm + ctr;
    let mut s = String::new();
    let _ = writeln!(s, r#"<svg xmlns="http://www.w3.org/2000/svg" width="{wmm:.3}mm" height="{wmm:.3}mm" viewBox="0 0 {wmm:.4} {wmm:.4}">"#);
    // plug outline, shrunk (disk) or grown (ring) by half the gap
    let plug_d = |off: f64| g.plug.map(|n| {
        let (s, n) = (g.size as f64, n as f64);
        let (a, b, lo, hi) = (n - off, s - n + off, -off, s + off);
        let pts = [(a, lo), (b, lo), (b, a), (hi, a), (hi, b), (b, b), (b, hi), (a, hi), (a, b), (lo, b), (lo, a), (a, a)];
        let mut d = String::new();
        for (i, (x, y)) in pts.iter().enumerate() { let _ = write!(d, "{}{:.4},{:.4} ", if i == 0 { "M" } else { "L" }, to(*x), to(*y)); }
        d + "Z"
    });
    let (plug_ring, plug_disk) = match style {
        // engraving: one shared cut path; the kerf provides the gap
        SvgStyle::Engrave => (plug_d(0.0), plug_d(0.0)),
        SvgStyle::Preview => (plug_d(g.gap / 2.0), plug_d(-g.gap / 2.0)),
    };
    let clip = match (is_ring, &plug_ring, &plug_disk) {
        (true, Some(pd), _) => format!("{} {}", circle_d(ctr, ctr, g.outer * mm), pd),
        (false, _, Some(pd)) => pd.clone(),
        (true, None, _) => format!("{} {}", circle_d(ctr, ctr, g.outer * mm), circle_d(ctr, ctr, (g.r + g.gap / 2.0) * mm)),
        (false, _, None) => circle_d(ctr, ctr, (g.r - g.gap / 2.0) * mm),
    };
    let id = if is_ring { "ring" } else { "disk" };
    let _ = writeln!(s, r#"<defs><clipPath id="clip-{id}"><path clip-rule="evenodd" d="{clip}"/></clipPath></defs>"#);
    if style == SvgStyle::Engrave {
        let _ = writeln!(s, r#"<!-- black = dark module (engrave/print), red = cut line -->"#);
    } else {
        let _ = writeln!(s, r#"<path fill="white" fill-rule="evenodd" d="{clip}"/>"#);
    }
    let _ = write!(s, r#"<g id="modules" clip-path="url(#clip-{id})" fill="black"><path d=""#);
    for y in 0..g.size {
        let mut x = 0;
        while x < g.size {
            if cells[y * g.size + x] == Some(true) {
                let x0 = x;
                while x < g.size && cells[y * g.size + x] == Some(true) { x += 1; }
                // slight overlap avoids hairline seams between adjacent rows
                let _ = write!(s, "M{:.4},{:.4}h{:.4}v{:.4}h{:.4}Z", to(x0 as f64), to(y as f64), (x - x0) as f64 * mm, mm * 1.001, -((x - x0) as f64) * mm);
            } else { x += 1; }
        }
    }
    let _ = writeln!(s, r#""/></g>"#);
    if style == SvgStyle::Engrave {
        let _ = writeln!(s, r#"<g id="cut" fill="none" stroke="red" stroke-width="0.05">"#);
        if is_ring { let _ = writeln!(s, r#"<circle cx="{ctr:.4}" cy="{ctr:.4}" r="{:.4}"/>"#, g.outer * mm); }
        match &plug_ring {
            Some(pd) => { let _ = writeln!(s, r#"<path d="{pd}"/>"#); }
            None => {
                let rr = if is_ring { g.r + g.gap / 2.0 } else { g.r - g.gap / 2.0 };
                let _ = writeln!(s, r#"<circle cx="{ctr:.4}" cy="{ctr:.4}" r="{:.4}"/>"#, rr * mm);
            }
        }
        let _ = writeln!(s, "</g>");
    }
    if is_ring {
        // index tick at 12 o'clock, outside the quiet zone, if there's room
        let r0 = g.size as f64 / 2.0 + 4.5;
        if g.outer - r0 > 1.2 {
            let (a, b) = (ctr - r0 * mm, ctr - (g.outer - 0.4) * mm);
            let _ = writeln!(s, r#"<path id="index-mark" fill="black" d="M{:.4},{:.4} L{:.4},{:.4} L{:.4},{:.4} Z"/>"#, ctr, a, ctr - 0.5 * mm, b, ctr + 0.5 * mm, b);
        }
    }
    s.push_str("</svg>\n");
    s
}

// ---------------------------------------------------------------- anatomy (for explaining a design)

/// What a module of the reading grid is for, when it isn't data.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FuncKind { Finder, Separator, Timing, Alignment, Format, Version, DarkModule }

/// Which function pattern covers cell (x, y), if any.
pub fn func_kind(l: &Layout, x: usize, y: usize) -> Option<FuncKind> {
    l.func[y * l.size + x]?;
    let s = l.size;
    for (fx, fy) in [(0, 0), (s - 7, 0), (0, s - 7)] {
        let near = |a: usize, f: usize| a + 1 >= f && a <= f + 7;
        if near(x, fx) && near(y, fy) {
            let inside = x >= fx && x < fx + 7 && y >= fy && y < fy + 7;
            return Some(if inside { FuncKind::Finder } else { FuncKind::Separator });
        }
    }
    if x == 8 && y == s - 8 { return Some(FuncKind::DarkModule); }
    let al = qr::alignment_positions(l.version, s);
    let n = al.len();
    for i in 0..n { for j in 0..n {
        if (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0) { continue; }
        if x.abs_diff(al[i]) <= 2 && y.abs_diff(al[j]) <= 2 { return Some(FuncKind::Alignment); }
    }}
    if x == 6 || y == 6 { return Some(FuncKind::Timing); }
    if x == 8 || y == 8 { return Some(FuncKind::Format); }
    Some(FuncKind::Version)
}

/// Meaning of a run of bits in one state's data stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    /// 4-bit mode indicator of a segment
    Mode,
    /// character count of a segment
    Count,
    /// encoded characters
    Text,
    /// 0000 end-of-message marker
    Terminator,
}

/// A run of bits in one state's data stream, at data-bit positions `start..start + len`.
#[derive(Clone, Debug)]
pub struct Piece {
    pub start: usize,
    pub len: usize,
    pub field: Field,
    /// index of the segment this belongs to
    pub seg: usize,
    /// "numeric", "alphanumeric", "byte" or "kanji"
    pub mode: &'static str,
    /// characters encoded by a Text piece
    pub text: String,
    /// the segment has no characters (identical filler shared by all states)
    pub filler: bool,
}

/// How one state's message is laid out in the data bits.
pub struct StateAnatomy {
    pub rot: usize,
    pub msg: Option<String>,
    /// reading-grid module values for this state ('1' dark)
    pub grid: Vec<bool>,
    pub pieces: Vec<Piece>,
    /// (block, index) of EC codewords that are deliberately wrong in this state
    pub wrong_ec: Vec<(usize, usize)>,
}

/// Everything needed to show which module does what.
pub struct Anatomy {
    pub func: Vec<Option<FuncKind>>,
    pub class: Vec<Class>,
    /// seam modules pinned to the cut's colour
    pub pinned: Vec<bool>,
    /// cells in reading order (zigzag), including remainder bits at the end
    pub zigzag: Vec<usize>,
    /// interleaved codeword order
    pub codewords: Vec<Cw>,
    pub block_data_len: Vec<usize>,
    pub ecc_len: usize,
    pub states: Vec<StateAnatomy>,
}

fn parse_stream(bits: &[bool], ver: u8) -> Vec<Piece> {
    const ALNUM: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    let rd = |t: usize, n: usize| (t..t + n).fold(0u32, |a, i| a << 1 | bits.get(i).copied().unwrap_or(false) as u32);
    let tier = if ver <= 9 { 0 } else if ver <= 26 { 1 } else { 2 };
    let mut out = Vec::new();
    let (mut t, mut seg) = (0usize, 0usize);
    while t + 4 <= bits.len() {
        let m = rd(t, 4);
        let (mode, cb) = match m {
            1 => ("numeric", [10, 12, 14][tier]),
            2 => ("alphanumeric", [9, 11, 13][tier]),
            4 => ("byte", [8, 16, 16][tier]),
            8 => ("kanji", [8, 10, 12][tier]),
            _ => {
                out.push(Piece { start: t, len: 4, field: Field::Terminator, seg, mode: "", text: String::new(), filler: false });
                break;
            }
        };
        let count = rd(t + 4, cb) as usize;
        let filler = count == 0;
        out.push(Piece { start: t, len: 4, field: Field::Mode, seg, mode, text: String::new(), filler });
        out.push(Piece { start: t + 4, len: cb, field: Field::Count, seg, mode, text: count.to_string(), filler });
        t += 4 + cb;
        let mut left = count;
        while left > 0 {
            let (n, w) = match mode {
                "numeric" => { let n = left.min(3); (n, [0, 4, 7, 10][n]) }
                "alphanumeric" => { let n = left.min(2); (n, [0, 6, 11][n]) }
                _ => (1, 8),
            };
            let v = rd(t, w);
            let text = match mode {
                "numeric" => format!("{:0width$}", v, width = n),
                "alphanumeric" if n == 2 => format!("{}{}", ALNUM[(v / 45) as usize % 45] as char, ALNUM[(v % 45) as usize] as char),
                "alphanumeric" => (ALNUM[v as usize % 45] as char).to_string(),
                _ => match char::from_u32(v) { Some(c) if !c.is_control() => c.to_string(), _ => format!("\\x{v:02x}") },
            };
            out.push(Piece { start: t, len: w, field: Field::Text, seg, mode, text, filler: false });
            t += w;
            left -= n;
        }
        seg += 1;
    }
    out
}

impl Solved {
    /// Which module does what, for every state (exact 90° positions).
    pub fn anatomy(&self) -> Anatomy {
        let d = &self.design;
        let l = &d.layout;
        let g = &d.geo;
        let size = g.size;
        let n = size * size;
        let pinned = (0..n).map(|p| {
            if self.seam == Seam::Free || g.class[p] != Class::Seam || l.func[p].is_some() { return false; }
            let (cx, cy) = ((p % size) as f64 + 0.5 - g.c, (p / size) as f64 + 0.5 - g.c);
            ((cx * cx + cy * cy).sqrt() - g.r).abs() < g.gap / 2.0 + 0.2
        }).collect();
        let div = qr::rs_divisor(l.ecc_len);
        let states = (0..4).map(|k| {
            let grid = self.reading_grid(k);
            let idx = self.rots.iter().position(|&r| r == k);
            let msg = idx.map(|i| self.msgs[i].clone());
            let pieces = match idx { Some(i) => parse_stream(&d.msg_bits[i], l.version), None => vec![] };
            // EC codewords that don't match the data (the ones spent on the design)
            let mut data = vec![0u8; l.num_data_codewords()];
            let mut ecc = vec![vec![0u8; l.ecc_len]; l.block_data_len.len()];
            for i in 0..l.num_codewords * 8 {
                let p = l.zigzag[i];
                if grid[p] ^ qr::mask_bit(l.mask, p % size, p / size) {
                    match l.cw_map[i / 8] {
                        Cw::Data { global } => data[global] |= 0x80 >> (i % 8),
                        Cw::Ecc { block, idx } => ecc[block][idx] |= 0x80 >> (i % 8),
                    }
                }
            }
            let mut wrong_ec = Vec::new();
            if idx.is_some() {
                for (b, e) in ecc.iter().enumerate() {
                    let off = l.block_offset(b);
                    let want = qr::rs_remainder(&data[off..off + l.block_data_len[b]], &div);
                    for (j, (a, c)) in want.iter().zip(e).enumerate() { if a != c { wrong_ec.push((b, j)); } }
                }
            }
            StateAnatomy { rot: k, msg, grid, pieces, wrong_ec }
        }).collect();
        Anatomy {
            func: (0..n).map(|p| func_kind(l, p % size, p / size)).collect(),
            class: g.class.clone(),
            pinned,
            zigzag: l.zigzag.clone(),
            codewords: l.cw_map.clone(),
            block_data_len: l.block_data_len.clone(),
            ecc_len: l.ecc_len,
            states,
        }
    }
}
