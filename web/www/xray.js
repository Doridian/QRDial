// "Behind the scenes" view: colour every module of the dial by what it does, for the position shown.
//
// Two overlays sit on the stage: one for the ring (static) and one for the disk (it carries the same
// rotation as the disk picture, so it turns with it). A third, static layer draws hover highlights and
// the reading path. All three use module coordinates.

const $ = (s, el = document) => el.querySelector(s);
const NS = 'http://www.w3.org/2000/svg';

const FUNC_NAMES = {
  F: 'Finder pattern', S: 'Separator (the light border around a finder)', T: 'Timing pattern',
  A: 'Alignment pattern', O: 'Format information (EC level + mask)', V: 'Version information', K: 'The fixed dark module',
};

// category -> [colour, legend label]
const LENSES = {
  parts: {
    title: 'Which piece each module is on',
    text: `The tag is two pieces. <b class="k-ring">Blue</b> modules are on the fixed ring: a reader sees them the
      same way in every position, so they have to suit all four messages at once. <b class="k-disk">Orange</b> ones are
      on the disk and swing round when you turn it. <b class="k-seam">Purple</b> ones are cut in half by the seam, so
      they sit on both pieces and must look the same in every position; the <b class="k-pin">pinned</b> ones are forced
      to the colour the cut itself reads as. Turn the dial: the blue stays put, the orange moves.`,
    cats: { ring: ['#2563eb', 'Ring (fixed)'], disk: ['#ea580c', 'Disk (turns)'], seam: ['#7c3aed', 'On the seam'], pin: ['#4c1d95', 'Seam, pinned to the cut colour'] },
  },
  structure: {
    title: 'The QR skeleton',
    text: `Every QR code has the same skeleton. Three <b class="k-F">finder</b> squares tell the reader where the code
      is and which way up it is. That's why they live on the ring: the reader takes "up" from the ring, so only the disk
      ever looks turned. <b class="k-T">Timing</b> stripes and <b class="k-A">alignment</b> marks fix the grid, and
      <b class="k-O">format info</b> says which EC level and mask are used. Everything else is
      <b class="k-data">data</b> and <b class="k-ec">error correction</b>. The disk's stripes and marks have to be right
      after every quarter turn too, so the solver pins those modules in all four orientations.`,
    cats: {
      F: ['#334155', 'Finder'], S: ['#94a3b8', 'Separator'], T: ['#0d9488', 'Timing'], A: ['#16a34a', 'Alignment'],
      O: ['#db2777', 'Format info'], V: ['#9333ea', 'Version info'], K: ['#be123c', 'Dark module'],
      data: ['#2563eb', 'Data'], ec: ['#d97706', 'Error correction'], ecbad: ['#dc2626', 'EC spent on the design'], rem: ['#a8a29e', 'Remainder (unused)'],
    },
  },
  message: {
    title: 'What the data bits say',
    text: `How this position's message is spelled out in the data bits. Each segment starts with a
      <b class="k-mode">mode</b> (what kind of characters follow) and a <b class="k-count">character count</b>, then the
      <b class="k-text">characters</b> themselves. Reading starts in the bottom-right corner, which is on the ring, so
      every position reads those first bits the same way. The solver fills shared stretches with identical
      <b class="k-fill">empty segments</b> or text the messages have in common, and fits what differs into stretches
      that land on the disk. After the <b class="k-term">end marker</b> the rest is <b class="k-free">free</b>: the solver
      picks those bits so the error correction comes out right for all positions at once.`,
    cats: {
      mode: ['#7c3aed', 'Mode'], count: ['#c026d3', 'Character count'], text: ['#2563eb', 'Characters'],
      fill: ['#78716c', 'Empty filler segment'], term: ['#dc2626', 'End marker'], free: ['#cbd5e1', 'Free (solver’s choice)'],
      ec: ['#f59e0b', 'Error correction'], fn: ['#a8a29e', 'Skeleton'],
    },
  },
  order: {
    title: 'The order a reader goes through the bits',
    text: `A reader walks the grid in two-module-wide columns, zig-zagging up and down from the bottom-right corner and
      skipping the skeleton. Every 8 modules make one codeword (a byte). <b class="k-data">Data</b> codewords come first,
      then <b class="k-ec">error correction</b>, shaded from light (early) to dark (late). Press play to watch the path.
      Because the start is on the ring, every position begins its message on modules they all share.`,
    cats: { data: ['#2563eb', 'Data codewords'], ec: ['#d97706', 'EC codewords'], rem: ['#a8a29e', 'Remainder'], fn: ['#a8a29e', 'Skeleton'] },
  },
};

const MODE_SHORT = { numeric: 'num', alphanumeric: 'an', byte: 'byte', kanji: 'kanji' };
const TEXT_ALT = '#0891b2';  // every other character group, so neighbours are told apart

const el = (tag, attrs = {}) => { const e = document.createElementNS(NS, tag); for (const k in attrs) e.setAttribute(k, attrs[k]); return e; };
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

function maskBit(mask, x, y) {
  switch (mask) {
    case 0: return (x + y) % 2 === 0;
    case 1: return y % 2 === 0;
    case 2: return x % 3 === 0;
    case 3: return (x + y) % 3 === 0;
    case 4: return (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0;
    case 5: return (x * y) % 2 + (x * y) % 3 === 0;
    case 6: return ((x * y) % 2 + (x * y) % 3) % 2 === 0;
    default: return (((x + y) % 2) + (x * y) % 3) % 2 === 0;
  }
}

// Mix a #rrggbb colour with white (t > 0) or black (t < 0).
function tint(hex, t) {
  const n = parseInt(hex.slice(1), 16);
  const ch = [n >> 16, (n >> 8) & 255, n & 255].map((c) => Math.round(t >= 0 ? c + (255 - c) * t : c * (1 + t)));
  return `rgb(${ch.join(',')})`;
}

export function createXray({ stage, panel, onTurnTo }) {
  const ringLayer = $('#xr-ring', stage), diskLayer = $('#xr-disk', stage), hlLayer = $('#xr-hl', stage);
  let d = null;          // design (generate output)
  let A = null;          // derived anatomy
  let lens = 'off';
  let k = 0;
  let pendingK = null, timer = 0;
  let focusCat = null;
  let hoverCell = -1;

  // ------------------------------------------------------------ derived data

  function derive(res) {
    const a = res.anatomy, size = res.size, n = size * size;
    const bitOf = new Int32Array(n).fill(-1);
    a.zigzag.forEach((p, i) => { bitOf[p] = i; });
    const ncw = a.codewords.length;
    const offsets = []; a.block_data_len.reduce((o, l, b) => { offsets[b] = o; return o + l; }, 0);
    const blockOfData = (g) => { let b = 0; while (b + 1 < offsets.length && offsets[b + 1] <= g) b++; return b; };
    const states = a.states.map((s) => {
      const pieceAt = new Int32Array(res.anatomy.block_data_len.reduce((x, y) => x + y, 0) * 8).fill(-1);
      const pieces = s.pieces.map(([start, len, field, seg, mode, text, filler], idx) => ({ idx, start, len, field, seg, mode, text, filler }));
      let ch = 0;
      for (const pc of pieces) {
        if (pc.field === 't') pc.alt = ch++ % 2 === 1;
        for (let t = pc.start; t < pc.start + pc.len && t < pieceAt.length; t++) pieceAt[t] = pc.idx;
      }
      const end = pieces.length ? pieces[pieces.length - 1].start + pieces[pieces.length - 1].len : 0;
      const wrong = new Set(s.wrong_ec.map(([b, i]) => `${b}:${i}`));
      return { ...s, pieces, pieceAt, end, wrong };
    });
    return { size, n, part: a.part, func: a.func, zigzag: a.zigzag, bitOf, ncw, codewords: a.codewords, offsets, blockOfData, ecc: a.ecc_len, states, mask: res.mask, rots: res.states };
  }

  const rotCw = (p, s) => { const x = p % s, y = (p / s) | 0; return x * s + (s - 1 - y); };
  const rotCcw = (p, s) => { const x = p % s, y = (p / s) | 0; return (s - 1 - x) * s + y; };
  const rotN = (p, j, f) => { for (let i = 0; i < j; i++) p = f(p, A.size); return p; };

  // What reading cell p is, in state j.
  function info(p, j) {
    const st = A.states[j];
    const f = A.func[p];
    const out = { p, part: A.part[p], dark: st.grid[p] === '1' };
    if (f !== '.') { out.func = f; return out; }
    const i = A.bitOf[p];
    out.bit = i;
    if (i >= A.ncw * 8) { out.rem = true; return out; }
    const cw = A.codewords[i >> 3];
    out.cw = i >> 3; out.cwBit = i & 7;
    out.value = out.dark !== maskBit(A.mask, p % A.size, (p / A.size) | 0);
    if (cw[0] === 1) {
      out.ec = { block: cw[1], idx: cw[2], wrong: st.wrong.has(`${cw[1]}:${cw[2]}`) };
    } else {
      const t = cw[1] * 8 + (i & 7);
      const b = A.blockOfData(cw[1]);
      out.data = { global: cw[1], t, block: b, byte: cw[1] - A.offsets[b] };
      const pi = st.pieceAt[t];
      if (pi >= 0) out.piece = st.pieces[pi];
    }
    return out;
  }

  function category(c, j) {
    switch (lens) {
      case 'parts': return c.part === 'r' ? 'ring' : c.part === 'd' ? 'disk' : c.part === 'p' ? 'pin' : 'seam';
      case 'structure':
        if (c.func) return c.func;
        if (c.rem) return 'rem';
        if (c.ec) return c.ec.wrong ? 'ecbad' : 'ec';
        return 'data';
      case 'message':
        if (c.func) return 'fn';
        if (c.rem) return 'free';
        if (c.ec) return 'ec';
        if (!c.piece || A.states[j].msg == null) return 'free';
        if (c.piece.filler) return 'fill';
        return { m: 'mode', c: 'count', t: 'text', e: 'term' }[c.piece.field];
      case 'order':
        if (c.func) return 'fn';
        if (c.rem) return 'rem';
        return c.ec ? 'ec' : 'data';
    }
  }

  function colour(c, cat) {
    let base = LENSES[lens].cats[cat][0];
    if (lens === 'message' && cat === 'text' && c.piece.alt) base = TEXT_ALT;
    if (lens === 'order' && (cat === 'data' || cat === 'ec')) {
      // light (early) to dark (late) within each kind; the module's own colour doesn't matter here
      const nData = A.codewords.filter((w) => w[0] === 0).length;
      const f = cat === 'data' ? c.cw / Math.max(1, nData - 1) : (c.cw - nData) / Math.max(1, A.ncw - nData - 1);
      return tint(base, 0.6 - 1.05 * f);
    }
    if (cat === 'fn') return c.dark ? tint(base, 0.3) : tint(base, 0.85);
    if (cat === 'free' && lens === 'message') return c.dark ? tint(base, -0.25) : tint(base, 0.55);
    return c.dark ? base : tint(base, 0.78);
  }

  // ------------------------------------------------------------ drawing

  function setupLayer(svg) {
    const s = A.size, half = d.geometry.outer + 1, c = s / 2;
    svg.setAttribute('viewBox', `${c - half} ${c - half} ${2 * half} ${2 * half}`);
    svg.replaceChildren();
  }

  function draw() {
    if (!A || lens === 'off') return;
    setupLayer(ringLayer); setupLayer(diskLayer); setupLayer(hlLayer);
    const s = A.size;
    const ringG = el('g', { 'shape-rendering': 'crispEdges' });
    const diskG = el('g', { 'shape-rendering': 'crispEdges' });
    const counts = {};
    for (let p = 0; p < A.n; p++) {
      const c = info(p, k);
      const cat = category(c, k);
      counts[cat] = (counts[cat] || 0) + 1;
      // disk modules are drawn where they physically are on the disk (it's rotated k quarter turns)
      const q = c.part === 'd' ? rotN(p, k, rotCcw) : p;
      const r = el('rect', { x: q % s, y: (q / s) | 0, width: 1.04, height: 1.04, fill: colour(c, cat) });
      r.dataset.cat = cat;
      (c.part === 'd' ? diskG : ringG).append(r);
    }
    ringLayer.append(ringG);
    diskLayer.append(diskG);
    // the cut, on top of the ring layer
    const g = d.geometry, cc = s / 2;
    if (g.plug == null) ringLayer.append(el('circle', { cx: cc, cy: cc, r: g.r, fill: 'none', stroke: '#111', 'stroke-width': Math.max(g.gap, 0.12) }));
    else {
      const nn = g.plug, z = s - nn;
      const pts = [[nn, 0], [z, 0], [z, nn], [s, nn], [s, z], [z, z], [z, s], [nn, s], [nn, z], [0, z], [0, nn], [nn, nn]];
      ringLayer.append(el('polygon', { points: pts.map((q) => q.join(',')).join(' '), fill: 'none', stroke: '#111', 'stroke-width': Math.max(g.gap, 0.12) }));
    }
    hlLayer.append(el('g', { class: 'hl' }));
    if (lens === 'order') drawPath();
    renderPanel(counts);
    applyFocus();
    hover(hoverCell);
  }

  function drawPath() {
    const s = A.size;
    const pts = A.zigzag.slice(0, A.ncw * 8).map((p) => `${(p % s) + 0.5},${((p / s) | 0) + 0.5}`);
    const path = el('polyline', { points: pts.join(' '), class: 'zz', fill: 'none' });
    hlLayer.prepend(path);
    const len = pts.length;
    path.style.setProperty('--len', len * 1.6);
  }

  function playPath() {
    const path = $('polyline.zz', hlLayer);
    if (!path) return;
    const L = path.getTotalLength();
    path.style.strokeDasharray = `${L}`;
    path.style.transition = 'none';
    path.style.strokeDashoffset = `${L}`;
    void path.getBoundingClientRect();
    const dur = Math.min(12, Math.max(4, A.ncw / 25));
    path.style.transition = `stroke-dashoffset ${dur}s linear, opacity .3s`;
    path.classList.add('playing');
    path.style.strokeDashoffset = '0';
  }

  // ------------------------------------------------------------ side panel

  function renderPanel(counts) {
    const L = LENSES[lens];
    const st = A.states[k];
    const legend = Object.entries(L.cats).filter(([c]) => counts[c]).map(([c, [col, label]]) =>
      `<li data-cat="${c}" tabindex="0"><i style="--c:${col};--l:${tint(col, 0.78)}"></i>${label}<small>${counts[c]}</small></li>`).join('');
    const pos = `<span class="xr-pos">${k * 90}° · ${st.msg == null ? '<i>unused position</i>' : esc(st.msg)}</span>`;
    let extra = '';
    if (lens === 'message') extra = ribbons();
    if (lens === 'order') extra = `<button type="button" class="xr-play">▶ Play reading path</button>`;
    if (lens === 'structure' && st.wrong.size) extra = `<p class="hint">In this position ${st.wrong.size} EC codeword(s) are deliberately wrong
      (the <b class="k-ecbad">red</b> ones): spending a little error correction gives the solver room to make all positions work.
      A reader just treats them as damage it can repair.</p>`;
    panel.innerHTML = `<h3>${L.title} ${pos}</h3><p class="xr-text">${L.text}</p>
      <ul class="xr-legend">${legend}</ul>${extra}
      <div class="xr-info" aria-live="polite"><span class="hint">Point at a module to see what it does.</span></div>`;
    for (const li of panel.querySelectorAll('.xr-legend li')) {
      const on = () => { focusCat = li.dataset.cat; applyFocus(); };
      const off = () => { focusCat = null; applyFocus(); };
      li.addEventListener('pointerenter', on); li.addEventListener('pointerleave', off);
      li.addEventListener('focus', on); li.addEventListener('blur', off);
    }
    $('.xr-play', panel)?.addEventListener('click', playPath);
    for (const r of panel.querySelectorAll('.rb-piece')) {
      const j = Number(r.closest('[data-state]').dataset.state);
      r.addEventListener('pointerenter', () => {
        const pc = A.states[j].pieces[Number(r.dataset.piece)];
        if (j === k) highlightPiece(pc.idx);
        $('.xr-info', panel).innerHTML = `<b>${j * 90}°, bits ${pc.start}–${pc.start + pc.len - 1}</b>: ${esc(pieceText(pc))}` +
          (j === k ? ' Its modules are outlined on the dial.' : ' Click to turn to this position and see its modules.');
      });
      r.addEventListener('pointerleave', () => { highlightPiece(-1); hover(-1); });
    }
    for (const row of panel.querySelectorAll('.rb-row[data-state]')) {
      row.addEventListener('click', () => { const j = Number(row.dataset.state); if (j !== k) onTurnTo(j); });
    }
  }

  function applyFocus() {
    for (const layer of [ringLayer, diskLayer]) layer.classList.toggle('focus', !!focusCat);
    for (const r of [...ringLayer.querySelectorAll('rect'), ...diskLayer.querySelectorAll('rect')]) r.classList.toggle('on', r.dataset.cat === focusCat);
  }

  // One bar per used position: what each data bit means, plus which stretch lands on the shared ring.
  function ribbons() {
    const used = A.states.filter((s) => s.msg != null);
    if (!used.length) return '';
    const shown = Math.min(A.states[0].pieceAt.length, Math.ceil(Math.max(...used.map((s) => s.end)) * 1.12) + 8);
    const total = A.states[0].pieceAt.length;
    const pct = (t) => `${(100 * t / shown).toFixed(3)}%`;
    const box = (t0, t1, col, cls = '', inner = '') => `<div class="rb-box ${cls}" style="left:${pct(t0)};width:${pct(t1 - t0)};background:${col}">${inner}</div>`;
    // data bit t -> cell, to see which bits are on shared cells
    const cellOfT = new Int32Array(total);
    A.zigzag.forEach((p, i) => { if (i < A.ncw * 8) { const cw = A.codewords[i >> 3]; if (cw[0] === 0) cellOfT[cw[1] * 8 + (i & 7)] = p; } });
    let shared = '';
    for (let t = 0; t < shown;) {
      const on = A.part[cellOfT[t]] !== 'd';
      let u = t; while (u < shown && (A.part[cellOfT[u]] !== 'd') === on) u++;
      shared += box(t, u, on ? LENSES.parts.cats.ring[0] : LENSES.parts.cats.disk[0]);
      t = u;
    }
    const C = LENSES.message.cats;
    const rows = used.map((s) => {
      const j = s.rot;
      let bars = '';
      for (const pc of s.pieces) {
        const cat = pc.filler ? 'fill' : { m: 'mode', c: 'count', t: 'text', e: 'term' }[pc.field];
        const col = cat === 'text' && pc.alt ? TEXT_ALT : C[cat][0];
        const label = pc.field === 't' || pc.field === 'c' ? pc.text : pc.field === 'm' ? MODE_SHORT[pc.mode] : 'end';
        // rough fit check: the bar is ~420px wide on a desktop, a character ~7px
        const fits = (pc.len / shown) * 420 >= label.length * 7 + 4;
        bars += box(pc.start, pc.start + pc.len, col, `rb-piece rb-${pc.field}`, fits ? `<span>${esc(label)}</span>` : '').replace('<div', `<div data-piece="${pc.idx}" title="${esc(pieceText(pc))}"`);
      }
      bars += box(s.end, shown, C.free[0]);
      return `<div class="rb-row${j === k ? ' cur' : ''}" data-state="${j}"${j === k ? '' : ' title="Click to turn to this position"'}><span>${j * 90}°</span><div class="rb-bar">${bars}</div></div>`;
    }).join('');
    return `<div class="ribbons"><div class="rb-row rb-shared"><span>where</span><div class="rb-bar">${shared}</div></div>${rows}
      <p class="hint">The first ${shown} of ${total} data bits, in reading order, for every position. The top strip shows where
        each bit lands: <b class="k-ring">on the ring</b>, where every position reads the same module, or
        <b class="k-disk">on the disk</b>, where each position can say its own thing. Wherever the strip is blue, the bars
        below have to agree bit for bit. Hover a box to find its modules.</p></div>`;
  }

  function highlightPiece(pi) {
    const g = $('g.hl', hlLayer);
    if (!g) return;
    g.replaceChildren();
    if (pi < 0) return;
    const pc = A.states[k].pieces[pi];
    for (let i = 0; i < A.ncw * 8; i++) {
      const cw = A.codewords[i >> 3];
      if (cw[0] !== 0) continue;
      const t = cw[1] * 8 + (i & 7);
      if (t >= pc.start && t < pc.start + pc.len) outline(g, A.zigzag[i], 'grp');
    }
  }

  function outline(g, p, cls) {
    g.append(el('rect', { x: p % A.size, y: (p / A.size) | 0, width: 1, height: 1, class: cls }));
  }

  // ------------------------------------------------------------ hover

  function pieceText(pc) {
    if (pc.field === 'e') return 'End marker (0000): the message stops here.';
    const kind = `${pc.mode} segment ${pc.seg + 1}`;
    if (pc.filler && pc.field === 'm') return `Mode of an empty ${pc.mode} segment: a zero-length filler, identical in every position.`;
    if (pc.filler) return `Character count 0 of an empty ${pc.mode} filler segment.`;
    if (pc.field === 'm') return `Mode indicator: “${pc.mode} characters follow” (${kind}).`;
    if (pc.field === 'c') return `Character count: ${pc.text} character${pc.text === '1' ? '' : 's'} follow (${kind}).`;
    return `Encodes “${pc.text}” (${kind}, ${pc.len} bits).`;
  }

  function roleText(c, j) {
    if (c.func) return FUNC_NAMES[c.func];
    if (c.rem) return 'Remainder bit: left over after the last codeword, ignored by readers.';
    let s = c.ec
      ? `Error-correction codeword ${c.ec.idx + 1} of block ${c.ec.block + 1}, bit ${c.cwBit + 1}/8.` + (c.ec.wrong ? ' <b class="k-ecbad">Deliberately wrong in this position.</b>' : '')
      : `Data codeword ${c.data.byte + 1} of block ${c.data.block + 1}, bit ${c.cwBit + 1}/8.`;
    if (c.data) {
      if (A.states[j].msg == null) s += ' Nothing is read here in this position.';
      else if (c.piece) s += ' ' + pieceText(c.piece);
      else s += ' After the end marker: a free bit the solver set so the error correction works out.';
    }
    return s;
  }

  const shortRole = (c, j) => {
    if (c.func) return FUNC_NAMES[c.func].replace(/ \(.*/, '').toLowerCase();
    if (c.rem) return 'remainder';
    if (c.ec) return 'error correction' + (c.ec.wrong ? ' (spent)' : '');
    if (A.states[j].msg == null) return 'data (unused position)';
    if (!c.piece) return 'free data bit';
    const pc = c.piece;
    if (pc.filler) return 'empty filler segment';
    return { m: `mode (${pc.mode})`, c: `character count (${pc.text})`, t: `“${pc.text}”`, e: 'end marker' }[pc.field];
  };

  function hover(p) {
    hoverCell = p;
    const g = $('g.hl', hlLayer);
    const box = $('.xr-info', panel);
    if (!g || !box) return;
    g.replaceChildren();
    if (p < 0) { box.innerHTML = '<span class="hint">Point at a module to see what it does.</span>'; return; }
    const c = info(p, k);
    // the whole codeword (or message piece) this module is part of
    if (lens === 'message' && c.piece) highlightPiece(c.piece.idx);
    else if (c.cw != null) for (let i = c.cw * 8; i < c.cw * 8 + 8; i++) outline(g, A.zigzag[i], 'grp');
    outline(g, p, 'cur');
    const s = A.size, x = p % s, y = (p / s) | 0;
    const val = c.value == null ? '' : `, which after unmasking is a <b>${c.value ? 1 : 0}</b>`;
    let where;
    if (c.part === 'r') where = 'On the <b class="k-ring">ring</b>: every position reads this exact module here, so its colour has to work for all of them.';
    else if (c.part === 's' || c.part === 'p') where = 'On the <b class="k-seam">seam</b>, so it belongs to both pieces and can\'t change between positions.' + (c.part === 'p' ? ' Pinned to the cut\'s colour.' : '');
    else {
      // the same physical disk module turns up elsewhere in the other positions, often doing something else
      const q = rotN(p, k, rotCcw);
      const others = A.states.filter((st) => st.rot !== k && st.msg != null).map((st) => {
        const pj = rotN(q, st.rot, rotCw);
        return `<li>at ${st.rot * 90}° it sits at (${pj % s}, ${(pj / s) | 0}) as ${esc(shortRole(info(pj, st.rot), st.rot))}</li>`;
      });
      where = 'On the <b class="k-disk">disk</b>.' + (others.length ? ' The same physical module does other jobs in the other positions:<ul>' + others.join('') + '</ul>' : '');
    }
    box.innerHTML = `<b>Module (${x}, ${y})</b>: ${c.dark ? 'dark' : 'light'}${val}.<br>${roleText(c, k)}<br>${where}`;
  }

  function cellAt(e) {
    if (!A) return -1;
    const r = ringLayer.getBoundingClientRect();
    const half = d.geometry.outer + 1, s = A.size;
    const u = (e.clientX - r.left) / r.width * 2 * half - half + s / 2;
    const v = (e.clientY - r.top) / r.height * 2 * half - half + s / 2;
    if (u < 0 || v < 0 || u >= s || v >= s) return -1;
    return Math.floor(v) * s + Math.floor(u);
  }

  // ------------------------------------------------------------ public

  return {
    load(res) { d = res; A = derive(res); k = 0; hoverCell = -1; draw(); },
    setLens(l) {
      lens = l;
      stage.classList.toggle('xray', l !== 'off');
      panel.hidden = l === 'off';
      if (l === 'off') { for (const s of [ringLayer, diskLayer, hlLayer]) s.replaceChildren(); return; }
      draw();
    },
    // Position changed. `delay` lets the disk finish its turn before its modules take on their new jobs.
    setState(j, delay = 0) {
      if (j === k && pendingK == null) return;
      pendingK = j;
      clearTimeout(timer);
      timer = setTimeout(() => { k = pendingK; pendingK = null; hoverCell = -1; draw(); }, delay);
    },
    pointer(e) { if (lens !== 'off' && A) { const p = cellAt(e); if (p !== hoverCell) hover(p); } },
    leave() { if (lens !== 'off' && hoverCell >= 0) hover(-1); },
    get lens() { return lens; },
  };
}
