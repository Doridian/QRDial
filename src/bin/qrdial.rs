//! Command-line front end: solve a design and write the engraving SVGs plus preview PNGs.

use clap::Parser;
use image::{GrayImage, Luma};
use qrdial::{Ecl, Event, Gray, Options, Seam, Shape, SvgStyle};
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(version, about = "Design a QR 'dial': a ring + rotating disk that decodes differently per 90° position")]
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
    #[arg(short, long, default_value = "L", value_parser = parse_ecl)]
    ecl: Ecl,
    /// Mask pattern 0-7. Default: try all.
    #[arg(long)]
    mask: Option<u8>,
    /// Seam radius in modules. Default: largest that keeps the finder patterns on the ring (falls back to
    /// also keeping format/version info there if that conflicts).
    #[arg(long)]
    radius: Option<f64>,
    /// Seam shape: `circle` (inner disk spins freely; index with detents) or `plug` (a square plug
    /// with notched corners that you lift, turn 90° and re-seat — ~50% more room).
    #[arg(long, default_value = "circle")]
    shape: Shape,
    /// Corner notch size for --shape plug, in modules (8 = just the finder patterns + separators).
    /// Default: 9, or 11 from version 7 up so version info stays put.
    #[arg(long)]
    notch: Option<usize>,
    /// Colour of modules the seam cuts through: `dark` (cut reads as a dark groove), `light`, or `free`.
    #[arg(long, default_value = "dark")]
    seam: Seam,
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

fn parse_ecl(s: &str) -> Result<Ecl, String> {
    let mut c = s.chars();
    match (c.next().and_then(Ecl::parse), c.next()) { (Some(e), None) => Ok(e), _ => Err("expected L, M, Q or H".into()) }
}

fn to_image(g: Gray) -> GrayImage { GrayImage::from_raw(g.width, g.height, g.data).expect("buffer size") }

fn run(args: Args) -> Result<bool, String> {
    let opts = Options {
        msgs: args.msgs.clone(), rots: args.rot.clone(), version: args.version, ecl: args.ecl, mask: args.mask,
        radius: args.radius, shape: args.shape, notch: args.notch, seam: args.seam, gap: args.gap, outer: args.outer,
        seed: args.seed, spend_ec: args.spend_ec, time_limit: args.time_limit, budget: args.budget,
        kanji_filler: args.kanji_filler, gap_shade: args.gap_shade,
    };
    let rots = opts.rotations()?;
    for (m, r) in args.msgs.iter().zip(&rots) { println!("state {r} ({:>3}°): {m:?}", r * 90); }

    let t0 = Instant::now();
    let solved = qrdial::solve(&opts, &mut |e| match e {
        Event::AttemptFailed { version, radius, mask, reason } if args.verbose => println!("version {version}, r {radius:.2}, mask {mask}: {reason}"),
        Event::VersionFailed { version } if !args.verbose => println!("version {version}: no solution"),
        Event::VersionSkipped { version, reason } if args.version.is_some() || args.verbose => eprintln!("version {version}: {reason}"),
        Event::Solved { seconds, .. } => println!("solved in {seconds:.2}s"),
        _ => {}
    })?;
    print!("{}", solved.summary(args.module_mm));

    let mut ok = true;
    for (k, r) in solved.self_check() {
        if let Err(e) = r { println!("self-check state {k}: FAIL {e}"); ok = false; }
    }
    let out = &args.out;
    std::fs::create_dir_all(out).map_err(|e| format!("{out}: {e}"))?;
    let write = |name: &str, data: String| std::fs::write(format!("{out}/{name}"), data).map_err(|e| format!("{out}/{name}: {e}"));
    let save = |name: &str, img: &GrayImage| img.save(format!("{out}/{name}")).map_err(|e| format!("{out}/{name}: {e}"));
    write("ring.svg", solved.svg(true, args.module_mm, SvgStyle::Engrave))?;
    write("disk.svg", solved.svg(false, args.module_mm, SvgStyle::Engrave))?;
    save("ring.png", &to_image(solved.render(0.0, 8, 255, true, false)))?;
    save("disk.png", &to_image(solved.render(0.0, 8, 255, false, true)))?;

    let ppm = 8;
    let gap_shade = args.gap_shade.unwrap_or(args.seam.default_gap_shade());
    let mut sheet: Vec<GrayImage> = Vec::new();
    for k in 0..4 {
        let raw = solved.render(k as f64 * 90.0, ppm, gap_shade, true, true);
        let got = qrdial::decode(&raw);
        let img = to_image(raw);
        save(&format!("state{k}.png"), &img)?;
        match rots.iter().position(|&r| r == k) {
            Some(i) => {
                let pass = got.iter().any(|s| s == &args.msgs[i]);
                ok &= pass;
                println!("state {k}: rqrr decode -> {got:?}  {}", if pass { "OK" } else { "FAIL" });
                if args.jitter > 0.0 && solved.geo().plug.is_none() {
                    for j in [-args.jitter, args.jitter] {
                        let raw = solved.render(k as f64 * 90.0 + j, ppm, gap_shade, true, true);
                        let pass = qrdial::decode(&raw).iter().any(|s| s == &args.msgs[i]);
                        save(&format!("jitter_state{k}_{j:+.1}.png"), &to_image(raw))?;
                        println!("         mis-indexed {j:+.1}°: {}", if pass { "OK" } else { "fail" });
                    }
                }
            }
            None => println!("state {k}: (unassigned) decodes to {got:?}"),
        }
        sheet.push(img);
    }
    // 2x2 contact sheet
    let w = sheet[0].width();
    let mut cs = GrayImage::from_pixel(2 * w + 10, 2 * w + 10, Luma([200]));
    for (i, im) in sheet.iter().enumerate() {
        image::imageops::overlay(&mut cs, im, ((i % 2) as u32 * (w + 10)) as i64, ((i / 2) as u32 * (w + 10)) as i64);
    }
    save("states.png", &cs)?;
    println!("wrote {out}/{{ring,disk}}.svg, ring/disk/state0-3/states.png  ({:.2}s total)", t0.elapsed().as_secs_f64());
    Ok(ok)
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(e) => { eprintln!("error: {e}"); ExitCode::FAILURE }
    }
}
