# QRDial

A QR code split into a fixed **outer ring** (finder patterns) and a **rotating inner disk**.
Each 90° position of the disk reads as a different, fully standards-valid QR code.

## In the browser

The web app (GitHub Pages, built from `web/`) runs the same Rust code compiled to WebAssembly, entirely client-side:
enter up to four messages, pick the shape and options, then grab the preview and turn it. The disk clicks into place
every 90° (the plug lifts out, turns and drops back in), and a QR decoder shows what a camera would read at the current
angle, including in between positions. You can download the engraving SVGs and preview PNGs, and copy the equivalent
CLI command. The page URL keeps the parameters, so you can share a link to a design.

*Behind the scenes* colours every module by what it does in the position shown: which piece it's on, the QR skeleton
(finders, timing, alignment, format info, data, error correction), what the data bits spell out, and the order a
reader goes through them. Point at a module to see its job, and where the same disk module ends up (and what it does)
in the other positions. In the *Message* view, a bar per position lines up the bitstreams against the stretches that
land on the shared ring.

Run it locally:

```
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130   # must match web/Cargo.toml
./web/build.sh
python3 -m http.server -d web/www 8000            # any static file server works
```

Deployment: `.github/workflows/pages.yml` runs the tests, builds the site and deploys it on every push to `main`.
In the repository settings, set *Pages → Source* to **GitHub Actions** once.

## Command line

```
cargo build --release
./target/release/qrdial -m HTTPS://X.CO/A -m HTTPS://X.CO/B -m HTTPS://X.CO/C -m HTTPS://X.CO/D
```

Output (in `out/`):

| file | what |
|---|---|
| `ring.svg`, `disk.svg` | engraving files in mm: black = dark module, red = cut line. Same canvas, so they stack |
| `state0..3.png`, `states.png` | previews of each position (disk turned 0/90/180/270° clockwise relative to the ring) |
| `ring.png`, `disk.png` | the two parts on their own |

`qrdial --help` lists every option. The solver only accepts designs whose rendered states decode with the built-in
decoder (rqrr).
`tools/verify_states.py` (ZXing + OpenCV, plus a photo simulation) and `tools/verify_svg.py` (rasterizes the SVGs,
rotates the disk, composites, decodes) are independent checks: `pip install zxing-cpp opencv-python-headless`, and
rsvg-convert for the SVG check.

## Code layout

| path | what |
|---|---|
| `src/qr.rs` | QR model 2 machinery: function patterns, zigzag placement, blocks, Reed-Solomon, masks |
| `src/plan.rs` | message planner (segment layout shared across states) |
| `src/gf2.rs` | GF(2) linear solver (rayon-parallel for big systems with the `parallel` feature) |
| `src/design.rs` | geometry, the joint solve, verification, SVG/raster output; the library API (`qrdial::solve`) |
| `src/bin/qrdial.rs` | the CLI (feature `cli`, on by default) |
| `web/` | wasm-bindgen wrapper (`web/src`) and the static site (`web/www`) |

## Shapes

* `--shape circle` (default): the disk spins inside the ring. It needs **detents**: in simulation the states still decode
  about ±1° off-index (ZXing ±1.5°), but fail at ±2°. Rule of thumb: a state breaks once the outermost disk cells have
  moved half a module, i.e. at about asin(0.5 / r) for a seam radius of r modules (the CLI summary prints r): ~2.9° at
  r = 10, ~1.4° at r = 20, ~1.2° for the demo's r ≈ 24.7. Many edge cells cross that line at the same angle, so
  errors arrive all at once and neither error correction nor the free modules can stretch it. Only the radius *in
  modules* matters (bigger modules don't help); shorter or more similar messages, or the plug shape, give a smaller disk.
* `--shape plug`: a square plug with notched corners that you lift out, turn and drop back in. It doesn't need to be
  round, so it holds ~50% more data. Same messages: version 5 (plug) vs. version 9 (circle).

## Physical notes

* **The cut should read dark** (dark backing plate behind the tag, or a blackened groove). Modules whose centre the cut
  passes through are pinned dark (`--seam dark`). Use `--seam light` for a light gap, or `--seam free` to squeeze out
  a bit more capacity at the cost of a few module errors along the seam.
* `--module-mm` sets the physical size. The defaults give a ~32 mm round tag (circle, v9) or ~23 mm (plug, v5) at 0.4 mm/module.
* Leave the area outside the code light. The ring extends past the code's corners and serves as the quiet zone.
* There's an index tick at 12 o'clock on the ring (state 0 = disk as drawn in `disk.svg`).

## How it works

1. **Geometry.** The reader takes its orientation from the finders, which are on the ring. So the ring always looks
   the same to the reader, and only the disk appears rotated. Each module is a variable: ring cells are shared by all
   states, disk cells show up rotated, and cells the seam crosses are tied together across their 4-cell rotation orbit.
   Function patterns of every state are pinned. That puts timing lines on all four sides of the disk, so **every state
   has intact timing**. Only versions whose alignment pattern layout is rotation-symmetric work (v1–14 and a few above).
2. **Message planning.** QR data starts in the bottom-right corner, which is always on the ring. That means every
   state's bitstream begins on cells that all states share. A depth-first search lays out the segments: identical
   aligned segments where the messages share text (shared text costs nothing on shared cells), zero-length segments
   as identical filler, and per-message dynamic programming in the private disk stretches. Every bit is checked against
   bits already pinned by other states.
3. **Reed-Solomon as a linear system.** RS parity is linear over GF(2), so all states' parity equations go into one
   matrix, solved by Gauss-Jordan elimination. The leftover freedom is filled randomly (`--seed`).
4. **The capacity law.** Sum the states' equations and every ring variable cancels, because each state sees it the
   same way. What's left only involves disk orbits. So roughly: *one state's EC bits must fit in (disk cells ÷ 4)*.
   Ring area hardly helps; disk area is everything. When it doesn't fit, the tool spends a few EC codewords per block
   as deliberate errors, choosing ring-heavy ones (`--spend-ec`, automatic by default, never more than half). It
   reports how much correction is left for real damage.

Tips: use EC level L (the default). Messages that share structure are cheapest: same length and a common prefix, like
`HTTPS://X.CO/A…D`. Uppercase alphanumeric is cheaper than byte mode. Unrelated messages of different lengths work too,
but need much bigger codes (about v20+).

## Caveats

* Verified with rqrr, ZXing, and OpenCV (both its detectors) on simulated renders, and scanned successfully with the
  camera on two different iPhones.
* Zero-length segments are valid per spec, and those decoders accept them, but some readers might not. The planner
  only uses them when messages don't share structure. The demo used none.
* A design can be valid code-for-code and still misread once rendered: from about v11 up the dark seam line can cut
  through the timing patterns, and rqrr then miscounts the grid size. So the solver renders every candidate and only
  accepts it if every state decodes, moving on to another radius, mask or version otherwise. This can pick a bigger
  version than strictly needed (ZXing and OpenCV may well have read the smaller one). If nothing decodes, try
  `--seam light`.
* The planner has a time limit per attempt, so on a slow machine (or in the browser) a borderline design can need a
  bigger version than it would natively. Raise the time limit under *Advanced* if that happens.

## License

[GNU Affero General Public License v3.0](LICENSE). The QR tables in `src/qr.rs` follow Nayuki's
[qrcodegen](https://github.com/nayuki/QR-Code-generator) (MIT).
