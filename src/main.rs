//! qrdial — a QR code split into a fixed outer ring (finders, format/version info)
//! and a rotatable inner disk. Each 90° position of the disk relative to the ring
//! decodes to a different message. All positions are solved jointly as one
//! GF(2) linear system, so every state is a fully valid code with zero errors.

mod gf2;
mod plan;
mod qr;

use clap::Parser;
use image::{GrayImage, Luma};
use qr::{Cw, Ecl, Layout};
use rand::{Rng, SeedableRng};
use std::fmt::Write as _;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(about = "Design a QR 'dial': a ring + rotating disk that decodes differently per 90° position")]
struct Args {
    /// Message for each state, in order. Repeat the flag: -m A -m B ...
    #[arg(short = 'm', long = "msg", required = true)]
    msgs: Vec<String>,
    /// Disk rotations (in 90° clockwise steps relative to the ring) the messages map to.
    /// Default: 1 msg -> 0; 2 msgs -> 0,2; 3 -> 0,1,2; 4 -> 0,1,2,3
    #[arg(long, value_delimiter = ',')]
    rot: Option<Vec<usize>>,
    /// QR version (1-40). Default: smallest that solves.
    #[arg(short, long)]
    version: Option<u8>,
    /// Error correction level L/M/Q/H. L gives by far the most room (EC is paid once per state).
    #[arg(short, long, default_value = "L")]
    ecl: char,
    /// Mask pattern 0-7. Default: try several.
    #[arg(long)]
    mask: Option<u8>,
    /// Seam radius in modules. Default: largest that keeps the finder patterns on the ring (falls back to
    /// also keeping format/version info there if that conflicts).
    #[arg(long)]
    radius: Option<f64>,
    /// Seam shape: `circle` (inner disk spins freely; index with detents) or `plug` (a square plug
    /// with notched corners that you lift, turn 90° and re-seat — ~50% more room).
    #[arg(long, default_value = "circle")]
    shape: String,
    /// Corner notch size for --shape plug, in modules (8 = just the finder patterns + separators).
    /// Default: smallest that works (9, or 11 from version 7 up so version info stays put).
    #[arg(long)]
    notch: Option<usize>,
    /// Colour of modules the seam cuts through: `dark` (cut reads as a dark groove), `light`, or `free`.
    #[arg(long, default_value = "dark")]
    seam: String,
    /// Width of the cut between ring and disk, in modules.
    #[arg(long, default_value_t = 0.15)]
    gap: f64,
    /// Outer radius of the ring, in modules. Default: covers the code corners plus margin.
    #[arg(long)]
    outer: Option<f64>,
    /// Physical module size in mm (for the SVGs).
    #[arg(long, default_value_t = 0.4)]
    module_mm: f64,
    /// Seed for the free (unconstrained) modules.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Output directory.
    #[arg(short, long, default_value = "out")]
    out: String,
    /// Also verify each state with the disk mis-indexed by ±this many degrees.
    #[arg(long, default_value_t = 0.0)]
    jitter: f64,
    /// Allow this many deliberately-wrong EC codewords per block in every state (picked on the ring,
    /// where they'd couple the states). Each frees 8 equations but costs 2 symbols of correction margin.
    /// Default: automatic — the least needed, never more than half the correction capacity.
    #[arg(long)]
    spend_ec: Option<usize>,
    /// Planner time limit per version/mask attempt, seconds.
    #[arg(long, default_value_t = 2.0)]
    time_limit: f64,
    /// Print every failed attempt.
    #[arg(long)]
    verbose: bool,
    /// Search budget (nodes) for the message planner per version/mask attempt.
    #[arg(long, default_value_t = 50_000)]
    budget: usize,
    /// Also allow zero-length Kanji segments as filler (shortest filler, slightly less conservative).
    #[arg(long)]
    kanji_filler: bool,
    /// Gray level (0=black..255=white) used for the seam gap in previews/verification.
    #[arg(long)]
    gap_shade: Option<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class { Ring, Disk, Seam }

struct Geo { size: usize, c: f64, r: f64, gap: f64, outer: f64, class: Vec<Class>, orbit: Vec<usize>, plug: Option<usize> }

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

fn build_geo(size: usize, r: f64, gap: f64, outer: f64, plug: Option<usize>) -> Geo {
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

struct Design { layout: Layout, geo: Geo, val: Vec<bool>, rank: usize, nfree_vars: usize, neq: usize, msg_bits: Vec<Vec<bool>>, filler_bits: usize, spend: usize }

fn try_design(args: &Args, rots: &[usize], version: u8, ecl: Ecl, mask: u8, r: f64, outer: f64, spends: &[usize], plug: Option<usize>) -> Result<Design, String> {
    let layout = Layout::new(version, ecl, mask);
    let size = layout.size;
    let n = size * size;
    let geo = build_geo(size, r, args.gap, outer, plug);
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
    if args.seam != "free" {
        let want = args.seam == "dark";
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
        fillers: plan::fillers(version, args.kanji_filler),
    };
    let msgs: Vec<Vec<u8>> = args.msgs.iter().map(|m| m.as_bytes().to_vec()).collect();
    let (streams, pstats) = plan::plan(&ctx, &msgs, &mut fixed, args.budget, std::time::Duration::from_secs_f64(args.time_limit)).map_err(|e| format!("planner: {e}"))?;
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
            for b in 0..skip.len() {
                let mut order: Vec<usize> = (0..ecc_len).collect();
                order.sort_by_key(|&e| std::cmp::Reverse(score[b][e]));
                for &e in order.iter().take(spend.min(ecc_len / 2)) { skip[b][e] = true; }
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
        let msg_bits_all = streams.clone();
        let _ = &pstats;
        let neq = rows.len();
        let mut rng = rand::rngs::StdRng::seed_from_u64(args.seed);
        let sol = match gf2::solve(rows, nfree, |_| rng.gen_bool(0.5)) {
            Ok(sol) => sol,
            Err((rank, bad)) => { last_err = format!("system inconsistent at spend {spend} ({} equations, rank {}, {} contradictions, {} free modules)", neq, rank, bad, nfree); continue; }
        };
        let val: Vec<bool> = (0..nvar).map(|v| match fixed[v] { Some(f) => f, None if free_idx[v] != usize::MAX => sol.values[free_idx[v]], None => false }).collect();
        return Ok(Design { layout, geo, val, rank: sol.rank, nfree_vars: sol.nvars, neq, msg_bits: msg_bits_all, filler_bits: pstats.filler_bits, spend });
    }
    Err(last_err)
}

/// Reconstruct the module grid seen by a reader with the disk at rotation k (exact 90° steps).
fn reading_grid(d: &Design, k: usize) -> Vec<bool> {
    let n = d.geo.size * d.geo.size;
    (0..n).map(|p| d.val[src(&d.geo, k, p)]).collect()
}

/// Internal codeword-level check: function patterns, RS parity, message prefix.
fn self_check(d: &Design, k: usize, mb: &[bool], spend: usize) -> Result<(), String> {
    let l = &d.layout;
    let g = reading_grid(d, k);
    for p in 0..g.len() { if let Some(v) = l.func[p] { if g[p] != v { return Err(format!("function module mismatch at {}", p)); } } }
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
    for b in 0..nb {
        let off = l.block_offset(b);
        let want = qr::rs_remainder(&data[off..off + l.block_data_len[b]], &div);
        let wrong = want.iter().zip(&ecc[b]).filter(|(a, b)| a != b).count();
        if wrong > spend { return Err(format!("{} wrong EC codewords in block {}", wrong, b)); }
    }
    for (t, &b) in mb.iter().enumerate() { if (data[t / 8] & (0x80 >> (t % 8)) != 0) != b { return Err(format!("message bit {} wrong", t)); } }
    Ok(())
}

// ---------------- physical parts ----------------
struct Parts { ring: Vec<Option<bool>>, disk: Vec<Option<bool>> }

fn parts(d: &Design) -> Parts {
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

/// Render the assembled tag with the disk rotated `angle` degrees clockwise relative to the ring.
fn render(g: &Geo, pt: &Parts, angle: f64, ppm: u32, gap_shade: u8, show_ring: bool, show_disk: bool) -> GrayImage {
    let margin = 3.0;
    let half = g.outer + margin;
    let w = (2.0 * half * ppm as f64).ceil() as u32;
    let (sn, cs) = (-angle).to_radians().sin_cos();
    let ss = 3;
    let mut img = GrayImage::new(w, w);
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
        img.put_pixel(px, py, Luma([(acc / (ss * ss) as u32) as u8]));
    }}
    img
}

fn decode(img: &GrayImage) -> Vec<String> {
    let mut prep = rqrr::PreparedImage::prepare(img.clone());
    prep.detect_grids().into_iter().filter_map(|g| g.decode().ok().map(|(_, s)| s)).collect()
}

fn circle_d(cx: f64, cy: f64, r: f64) -> String {
    format!("M{:.4},{:.4} a{r:.4},{r:.4} 0 1,0 {:.4},0 a{r:.4},{r:.4} 0 1,0 {:.4},0 Z", cx - r, cy, 2.0 * r, -2.0 * r)
}

fn svg_part(g: &Geo, cells: &[Option<bool>], mm: f64, is_ring: bool) -> String {
    let half = g.outer + 1.0;
    let wmm = 2.0 * half * mm;
    let ctr = wmm / 2.0;
    let to = |m: f64| (m - g.c) * mm + ctr;
    let mut s = String::new();
    let _ = writeln!(s, r#"<svg xmlns="http://www.w3.org/2000/svg" width="{wmm:.3}mm" height="{wmm:.3}mm" viewBox="0 0 {wmm:.4} {wmm:.4}">"#);
    let plug_d = g.plug.map(|n| {
        let (s, n) = (g.size as f64, n as f64);
        let pts = [(n, 0.0), (s - n, 0.0), (s - n, n), (s, n), (s, s - n), (s - n, s - n), (s - n, s), (n, s), (n, s - n), (0.0, s - n), (0.0, n), (n, n)];
        let mut d = String::new();
        for (i, (x, y)) in pts.iter().enumerate() { let _ = write!(d, "{}{:.4},{:.4} ", if i == 0 { "M" } else { "L" }, to(*x), to(*y)); }
        d + "Z"
    });
    let clip = match (&plug_d, is_ring) {
        (Some(pd), true) => format!("{} {}", circle_d(ctr, ctr, g.outer * mm), pd),
        (Some(pd), false) => pd.clone(),
        (None, true) => format!("{} {}", circle_d(ctr, ctr, g.outer * mm), circle_d(ctr, ctr, (g.r + g.gap / 2.0) * mm)),
        (None, false) => circle_d(ctr, ctr, (g.r - g.gap / 2.0) * mm),
    };
    let _ = writeln!(s, r#"<defs><clipPath id="c"><path clip-rule="evenodd" d="{clip}"/></clipPath></defs>"#);
    let _ = writeln!(s, r#"<!-- black = dark module (engrave/print), red = cut line -->"#);
    let _ = write!(s, r#"<g id="modules" clip-path="url(#c)" fill="black"><path d=""#);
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
    let _ = writeln!(s, r#"<g id="cut" fill="none" stroke="red" stroke-width="0.05">"#);
    if is_ring { let _ = writeln!(s, r#"<circle cx="{ctr:.4}" cy="{ctr:.4}" r="{:.4}"/>"#, g.outer * mm); }
    match &plug_d {
        Some(pd) => { let _ = writeln!(s, r#"<path d="{pd}"/>"#); }
        None => {
            let rr = if is_ring { g.r + g.gap / 2.0 } else { g.r - g.gap / 2.0 };
            let _ = writeln!(s, r#"<circle cx="{ctr:.4}" cy="{ctr:.4}" r="{:.4}"/>"#, rr * mm);
        }
    }
    let _ = writeln!(s, "</g>");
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

fn main() {
    let args = Args::parse();
    let ecl = Ecl::parse(args.ecl).expect("ecl must be L/M/Q/H");
    let rots: Vec<usize> = args.rot.clone().unwrap_or_else(|| match args.msgs.len() { 1 => vec![0], 2 => vec![0, 2], 3 => vec![0, 1, 2], 4 => vec![0, 1, 2, 3], _ => panic!("1-4 messages") });
    assert_eq!(rots.len(), args.msgs.len(), "--rot must list one rotation per message");
    assert!(rots.iter().all(|&r| r < 4), "rotations are 0..3");
    for (m, r) in args.msgs.iter().zip(&rots) { println!("state {r} ({:>3}°): {:?}", r * 90, m); }

    let versions: Vec<u8> = match args.version { Some(v) => vec![v], None => (1..=40).collect() };
    let masks: Vec<u8> = match args.mask { Some(m) => vec![m], None => (0..8).collect() };
    let t0 = Instant::now();
    let mut design = None;
    'outer: for &v in &versions {
        // cheap pre-filter: equations vs. modules
        let l = Layout::new(v, ecl, 0);
        let ecc_total = l.ecc_len * l.block_data_len.len();
        let msg_bytes: usize = args.msgs.iter().map(|m| m.len() * 3 / 4).sum();
        let max_spend = args.spend_ec.unwrap_or(l.ecc_len / 4).min(l.ecc_len / 2);
        let eq_bytes = rots.len() * (ecc_total - max_spend * l.block_data_len.len());
        if args.version.is_none() && eq_bytes + msg_bytes > l.num_codewords { continue; }
        let size = l.size;
        let al = qr::alignment_positions(v, size);
        if !al.iter().all(|&a| al.contains(&(size - 1 - a))) {
            if args.version.is_some() { eprintln!("version {v}: alignment layout isn't rotation-symmetric, can't work"); }
            continue;
        }
        let outer = args.outer.unwrap_or((size as f64 / 2.0) * 2f64.sqrt() + 2.5);
        let plugs: Vec<Option<usize>> = if args.shape == "plug" {
            match args.notch { Some(n) => vec![Some(n)], None => if v >= 7 { vec![Some(11)] } else { vec![Some(9)] } }
        } else { vec![None] };
        let plug = plugs[0];
        // circle: try the big disk (only finders stay on the ring) first, then the conservative one
        let radii: Vec<f64> = match (args.radius, plug) {
            (_, Some(_)) => vec![0.0],
            (Some(r), None) => vec![r],
            (None, None) => vec![max_radius(size, v, args.gap, true), max_radius(size, v, args.gap, false)],
        };
        let spends: Vec<usize> = match args.spend_ec { Some(sp) => vec![sp], None => (0..=max_spend).collect() };
        for &r in &radii { for &mk in &masks {
            let t = Instant::now();
            match try_design(&args, &rots, v, ecl, mk, r, outer, &spends, plug) {
                Ok(d) => {
                    println!("version {v} ({size}x{size}), mask {mk}, {} EC codewords/block spent: solved in {:.2}s  — {} equations, rank {}, {} free modules, {} left as free choice",
                        d.spend, t.elapsed().as_secs_f64(), d.neq, d.rank, d.nfree_vars, d.nfree_vars - d.rank);
                    println!("  identical filler bits per stream: {}", d.filler_bits);
                    design = Some(d);
                    break 'outer;
                }
                Err(e) => if args.verbose { println!("version {v}, r {r:.2}, mask {mk}: {e}") },
            }
        }}
        if !args.verbose { println!("version {v}: no solution"); }
    }
    let Some(d) = design else { eprintln!("no solution found"); std::process::exit(1) };
    let g = &d.geo;
    let n = g.size * g.size;
    let cnt = |c| g.class.iter().filter(|&&x| x == c).count();
    match g.plug {
        None => {
            println!("seam radius {:.2} modules, gap {:.2}, outer radius {:.2}  |  ring {} / disk {} / seam {} cells", g.r, g.gap, g.outer, cnt(Class::Ring), cnt(Class::Disk), cnt(Class::Seam));
            println!("physical size at {} mm/module: ring Ø {:.1} mm, disk Ø {:.1} mm", args.module_mm, 2.0 * g.outer * args.module_mm, 2.0 * (g.r - g.gap / 2.0) * args.module_mm);
        }
        Some(n) => {
            println!("plug: {s}x{s} modules with {n}x{n} corner notches  |  ring {} / plug {} cells", cnt(Class::Ring), cnt(Class::Disk), s = g.size);
            println!("physical size at {} mm/module: ring Ø {:.1} mm, plug {:.1} mm square", args.module_mm, 2.0 * g.outer * args.module_mm, g.size as f64 * args.module_mm);
        }
    }

    let nb = d.layout.block_data_len.len();
    let corr = d.layout.ecc_len / 2;
    println!("error correction left for real-world damage: {} of {} codewords per block ({} blocks){}", corr - d.spend.min(corr), corr, nb,
        if d.spend > 0 { format!(" — {} spent on the design", d.spend) } else { String::new() });
    let mut ok = true;
    for (i, &k) in rots.iter().enumerate() {
        if let Err(e) = self_check(&d, k, &d.msg_bits[i], d.spend) { println!("self-check state {k}: FAIL {e}"); ok = false; }
    }
    let _ = n;
    std::fs::create_dir_all(&args.out).unwrap();
    let pt = parts(&d);
    std::fs::write(format!("{}/ring.svg", args.out), svg_part(g, &pt.ring, args.module_mm, true)).unwrap();
    std::fs::write(format!("{}/disk.svg", args.out), svg_part(g, &pt.disk, args.module_mm, false)).unwrap();
    render(g, &pt, 0.0, 8, 255, true, false).save(format!("{}/ring.png", args.out)).unwrap();
    render(g, &pt, 0.0, 8, 255, false, true).save(format!("{}/disk.png", args.out)).unwrap();

    let ppm = 8;
    let gap_shade = args.gap_shade.unwrap_or(if args.seam == "light" { 230 } else { 40 });
    let mut sheet: Vec<GrayImage> = Vec::new();
    for k in 0..4 {
        let img = render(g, &pt, k as f64 * 90.0, ppm, gap_shade, true, true);
        img.save(format!("{}/state{}.png", args.out, k)).unwrap();
        if std::env::var("QRDIAL_DEBUG").is_ok() {
            let gr = reading_grid(&d, k);
            let txt: String = (0..g.size).map(|y| (0..g.size).map(|x| if gr[y * g.size + x] { '1' } else { '0' }).collect::<String>() + "\n").collect();
            std::fs::write(format!("{}/state{}.txt", args.out, k), format!("{} {} {}\n{}", g.size, g.outer, ppm, txt)).unwrap();
        }
        let got = decode(&img);
        match rots.iter().position(|&r| r == k) {
            Some(i) => {
                let pass = got.iter().any(|s| s == &args.msgs[i]);
                ok &= pass;
                println!("state {k}: rqrr decode -> {:?}  {}", got, if pass { "OK" } else { "FAIL" });
                if args.jitter > 0.0 && g.plug.is_none() {
                    for j in [-args.jitter, args.jitter] {
                        let ij = render(g, &pt, k as f64 * 90.0 + j, ppm, gap_shade, true, true);
                        ij.save(format!("{}/jitter_state{}_{:+.1}.png", args.out, k, j)).unwrap();
                        let gj = decode(&ij);
                        println!("         mis-indexed {:+.1}°: {}", j, if gj.iter().any(|s| s == &args.msgs[i]) { "OK" } else { "fail" });
                    }
                }
            }
            None => println!("state {k}: (unassigned) decodes to {:?}", got),
        }
        sheet.push(img);
    }
    // 2x2 contact sheet
    let w = sheet[0].width();
    let mut cs = GrayImage::from_pixel(2 * w + 10, 2 * w + 10, Luma([200]));
    for (i, im) in sheet.iter().enumerate() {
        image::imageops::overlay(&mut cs, im, ((i % 2) as u32 * (w + 10)) as i64, ((i / 2) as u32 * (w + 10)) as i64);
    }
    cs.save(format!("{}/states.png", args.out)).unwrap();
    println!("wrote {}/{{ring,disk}}.svg, ring/disk/state0-3/states.png  ({:.2}s total)", args.out, t0.elapsed().as_secs_f64());
    if !ok { std::process::exit(2); }
}
