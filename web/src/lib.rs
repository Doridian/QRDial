//! WebAssembly bindings for the browser front end (see web/www). Meant to run in a Web Worker:
//! `generate` blocks for as long as the search takes.
//!
//! `generate` returns a `model` (geometry + module values of both parts). `render` and `decode_at`
//! take that model back, so they don't depend on state kept inside a particular worker.

use qrdial::design::{build_geo, Class, Field, FuncKind, Parts};
use qrdial::qr::Cw;
use qrdial::{Ecl, Event, Options, Seam, Shape, SvgStyle};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
#[serde(default)]
struct Params {
    msgs: Vec<String>,
    rots: Option<Vec<usize>>,
    version: Option<u8>,
    ecl: String,
    mask: Option<u8>,
    radius: Option<f64>,
    shape: String,
    notch: Option<usize>,
    seam: String,
    gap: f64,
    outer: Option<f64>,
    seed: u64,
    spend_ec: Option<usize>,
    time_limit: f64,
    budget: usize,
    kanji_filler: bool,
    module_mm: f64,
}

impl Default for Params {
    fn default() -> Self {
        let o = Options::default();
        Params {
            msgs: vec![], rots: None, version: None, ecl: "L".into(), mask: None, radius: None, shape: "circle".into(),
            notch: None, seam: "dark".into(), gap: o.gap, outer: None, seed: o.seed, spend_ec: None,
            time_limit: o.time_limit, budget: o.budget, kanji_filler: false, module_mm: 0.4,
        }
    }
}

#[derive(Serialize)]
struct StateOut {
    rot: usize,
    msg: Option<String>,
    decoded: Vec<String>,
    ok: bool,
    check: Option<String>,
}

#[derive(Serialize)]
struct Geometry { size: usize, r: f64, gap: f64, outer: f64, plug: Option<usize>, canvas_mm: f64 }

/// Just enough to re-render a design: geometry plus each part's modules
/// ('1' dark, '0' light, '-' not on that part), row-major.
#[derive(Serialize, Deserialize)]
struct Model { size: usize, r: f64, gap: f64, outer: f64, plug: Option<usize>, gap_shade: u8, ring: String, disk: String }

fn cells_to_str(c: &[Option<bool>]) -> String {
    c.iter().map(|v| match v { Some(true) => '1', Some(false) => '0', None => '-' }).collect()
}
fn str_to_cells(s: &str) -> Vec<Option<bool>> {
    s.chars().map(|c| match c { '1' => Some(true), '0' => Some(false), _ => None }).collect()
}

#[derive(Serialize)]
struct Output {
    summary: String,
    version: u8,
    size: usize,
    mask: u8,
    ecl: String,
    ec_left: usize,
    ec_total: usize,
    blocks: usize,
    spend: usize,
    shape: &'static str,
    module_mm: f64,
    diameter_mm: f64,
    inner_mm: f64,
    geometry: Geometry,
    gap_shade: u8,
    model: Model,
    states: Vec<StateOut>,
    ring_svg: String,
    disk_svg: String,
    ring_preview: String,
    disk_preview: String,
    anatomy: AnatomyOut,
}

/// Which module does what (see `qrdial::Anatomy`), compact for the "X-ray" view.
#[derive(Serialize)]
struct AnatomyOut {
    /// per cell: 'r' ring, 'd' disk, 's' seam, 'p' seam pinned to the cut's colour
    part: String,
    /// per cell: function pattern ('F' finder, 'S' separator, 'T' timing, 'A' alignment, 'O' format,
    /// 'V' version, 'K' dark module) or '.' for data/EC
    func: String,
    /// cells in reading order; bit i belongs to codeword i / 8, anything past the codewords is remainder
    zigzag: Vec<usize>,
    /// interleaved codewords: [0, global data index] or [1, block, index within the block's EC]
    codewords: Vec<Vec<usize>>,
    block_data_len: Vec<usize>,
    ecc_len: usize,
    states: Vec<StateAnatomyOut>,
}

#[derive(Serialize)]
struct StateAnatomyOut {
    rot: usize,
    msg: Option<String>,
    grid: String,
    /// [start bit, length, field ('m' mode, 'c' count, 't' text, 'e' end), segment, mode, text, filler]
    pieces: Vec<(usize, usize, char, usize, &'static str, String, bool)>,
    wrong_ec: Vec<(usize, usize)>,
}

fn anatomy(s: &qrdial::Solved) -> AnatomyOut {
    let a = s.anatomy();
    AnatomyOut {
        part: a.class.iter().zip(&a.pinned).map(|(c, &pin)| match c { Class::Ring => 'r', Class::Disk => 'd', Class::Seam if pin => 'p', Class::Seam => 's' }).collect(),
        func: a.func.iter().map(|f| match f {
            None => '.', Some(FuncKind::Finder) => 'F', Some(FuncKind::Separator) => 'S', Some(FuncKind::Timing) => 'T',
            Some(FuncKind::Alignment) => 'A', Some(FuncKind::Format) => 'O', Some(FuncKind::Version) => 'V', Some(FuncKind::DarkModule) => 'K',
        }).collect(),
        zigzag: a.zigzag,
        codewords: a.codewords.iter().map(|c| match *c { Cw::Data { global } => vec![0, global], Cw::Ecc { block, idx } => vec![1, block, idx] }).collect(),
        block_data_len: a.block_data_len,
        ecc_len: a.ecc_len,
        states: a.states.into_iter().map(|st| StateAnatomyOut {
            rot: st.rot,
            msg: st.msg,
            grid: st.grid.iter().map(|&b| if b { '1' } else { '0' }).collect(),
            pieces: st.pieces.into_iter().map(|p| (p.start, p.len, match p.field { Field::Mode => 'm', Field::Count => 'c', Field::Text => 't', Field::Terminator => 'e' }, p.seg, p.mode, p.text, p.filler)).collect(),
            wrong_ec: st.wrong_ec,
        }).collect(),
    }
}

fn options(p: &Params) -> Result<Options, String> {
    let mut c = p.ecl.chars();
    let ecl = match (c.next().and_then(Ecl::parse), c.next()) { (Some(e), None) => e, _ => return Err("EC level must be L, M, Q or H".into()) };
    Ok(Options {
        msgs: p.msgs.clone(), rots: p.rots.clone(), version: p.version, ecl, mask: p.mask, radius: p.radius,
        shape: p.shape.parse::<Shape>()?, notch: p.notch, seam: p.seam.parse::<Seam>()?, gap: p.gap, outer: p.outer,
        seed: p.seed, spend_ec: p.spend_ec, time_limit: p.time_limit, budget: p.budget, kanji_filler: p.kanji_filler,
        gap_shade: None,
    })
}

fn emit(cb: &js_sys::Function, v: serde_json::Value) {
    let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&v.to_string()));
}

/// Solve a design. `params` is JSON (see `Params`); `progress` gets JSON event strings.
/// Returns the result as JSON.
#[wasm_bindgen]
pub fn generate(params: &str, progress: &js_sys::Function) -> Result<String, JsError> {
    let p: Params = serde_json::from_str(params).map_err(|e| JsError::new(&format!("bad parameters: {e}")))?;
    if !(p.module_mm > 0.0) { return Err(JsError::new("module size must be positive")); }
    let o = options(&p).map_err(|e| JsError::new(&e))?;
    let solved = qrdial::solve(&o, &mut |e| match e {
        Event::Version { version, attempts } => emit(progress, serde_json::json!({ "kind": "version", "version": version, "attempts": attempts })),
        Event::AttemptFailed { version, mask, reason, .. } => emit(progress, serde_json::json!({ "kind": "attempt", "version": version, "mask": mask, "reason": reason })),
        Event::VersionFailed { version } => emit(progress, serde_json::json!({ "kind": "failed", "version": version })),
        Event::VersionSkipped { .. } => {}
        Event::Solved { version, mask, seconds } => emit(progress, serde_json::json!({ "kind": "solved", "version": version, "mask": mask, "seconds": seconds })),
    }).map_err(|e| JsError::new(&e))?;
    emit(progress, serde_json::json!({ "kind": "verify" }));

    let gap_shade = solved.seam.default_gap_shade();
    let checks = solved.self_check();
    let states = (0..4).map(|k| {
        let idx = solved.rots.iter().position(|&r| r == k);
        let msg = idx.map(|i| solved.msgs[i].clone());
        let decoded = qrdial::decode(&solved.render(k as f64 * 90.0, 8, gap_shade, true, true));
        let check = checks.iter().find(|c| c.0 == k).and_then(|c| c.1.clone().err());
        let ok = msg.as_ref().is_some_and(|m| decoded.contains(m)) && check.is_none();
        StateOut { rot: k, msg, decoded, ok, check }
    }).collect();

    let d = &solved.design;
    let g = solved.geo();
    let mm = p.module_mm;
    let (ec_left, ec_total) = solved.ec_left();
    let out = Output {
        summary: solved.summary(mm),
        version: d.layout.version,
        size: g.size,
        mask: d.layout.mask,
        ecl: format!("{:?}", d.layout.ecl),
        ec_left,
        ec_total,
        blocks: d.layout.block_data_len.len(),
        spend: d.spend,
        shape: if g.plug.is_some() { "plug" } else { "circle" },
        module_mm: mm,
        diameter_mm: 2.0 * g.outer * mm,
        inner_mm: match g.plug { Some(_) => g.size as f64 * mm, None => 2.0 * (g.r - g.gap / 2.0) * mm },
        geometry: Geometry { size: g.size, r: g.r, gap: g.gap, outer: g.outer, plug: g.plug, canvas_mm: 2.0 * (g.outer + 1.0) * mm },
        gap_shade,
        model: { let pt = solved.parts(); Model { size: g.size, r: g.r, gap: g.gap, outer: g.outer, plug: g.plug, gap_shade, ring: cells_to_str(&pt.ring), disk: cells_to_str(&pt.disk) } },
        states,
        ring_svg: solved.svg(true, mm, SvgStyle::Engrave),
        disk_svg: solved.svg(false, mm, SvgStyle::Engrave),
        ring_preview: solved.svg(true, mm, SvgStyle::Preview),
        disk_preview: solved.svg(false, mm, SvgStyle::Preview),
        anatomy: anatomy(&solved),
    };
    serde_json::to_string(&out).map_err(|e| JsError::new(&e.to_string()))
}

fn load(model: &str) -> Result<(qrdial::design::Geo, Parts, u8), JsError> {
    let m: Model = serde_json::from_str(model).map_err(|e| JsError::new(&format!("bad model: {e}")))?;
    let (ring, disk) = (str_to_cells(&m.ring), str_to_cells(&m.disk));
    if !(1..=177).contains(&m.size) || ring.len() != m.size * m.size || disk.len() != ring.len() {
        return Err(JsError::new("bad model: size mismatch"));
    }
    Ok((build_geo(m.size, m.r, m.gap, m.outer, m.plug), Parts { ring, disk }, m.gap_shade))
}

/// Greyscale render of a model (square, width = sqrt(len)), disk turned `angle`° clockwise.
/// `parts`: 0 = assembled, 1 = ring only, 2 = disk only.
#[wasm_bindgen]
pub fn render(model: &str, angle: f64, ppm: u32, parts: u8) -> Result<Vec<u8>, JsError> {
    let (g, pt, shade) = load(model)?;
    let shade = if parts == 0 { shade } else { 255 };
    Ok(qrdial::design::render(&g, &pt, angle, ppm.clamp(1, 40), shade, parts != 2, parts != 1).data)
}

/// Decode a model with the disk at an arbitrary angle (roughly what a camera would read). JSON array.
#[wasm_bindgen]
pub fn decode_at(model: &str, angle: f64) -> Result<String, JsError> {
    let (g, pt, shade) = load(model)?;
    let got = qrdial::decode(&qrdial::design::render(&g, &pt, angle, 5, shade, true, true));
    Ok(serde_json::to_string(&got).unwrap_or_default())
}
