// QRDial web front end: form -> wasm worker -> interactive dial + downloads.

import { createXray } from './xray.js';

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];

const ALNUM = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:';
const DEFAULT_MSGS = ['HTTPS://X.CO/A', 'HTTPS://X.CO/B', 'HTTPS://X.CO/C', 'HTTPS://X.CO/D'];
const MAGNET = 12;      // degrees around a detent where the disk gets pulled in
const PNG_PPM = 10;     // pixels per module for PNG downloads

const form = $('#form');
const stage = $('#stage');
const disk = $('#disk');          // wrapper that turns: the disk picture + its x-ray overlay
const diskImg = $('#disk-img');
const ring = $('#ring');
const backing = $('#backing');
const resultEl = $('#result');

// ---------------------------------------------------------------- worker

let worker = null;
let nextId = 1;
const pending = new Map();

function spawnWorker() {
  worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });
  worker.onmessage = ({ data }) => {
    const p = pending.get(data.id);
    if (!p) return;
    if (data.progress) { p.onProgress?.(data.progress); return; }
    pending.delete(data.id);
    if (data.error !== undefined) p.reject(new Error(data.error)); else p.resolve(data.result);
  };
  worker.onerror = (e) => {
    for (const p of pending.values()) p.reject(new Error(e.message || 'worker failed to start'));
    pending.clear();
  };
}

function call(type, payload = {}, onProgress) {
  if (!worker) spawnWorker();
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject, onProgress });
    worker.postMessage({ id, type, ...payload });
  });
}

function killWorker() {
  worker?.terminate();
  worker = null;
  for (const p of pending.values()) p.reject(new Error('cancelled'));
  pending.clear();
}

// ---------------------------------------------------------------- form

function degIcon(k) {
  return `<svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="8.5" fill="none" stroke="currentColor" stroke-width="1.5"/>` +
    `<line x1="10" y1="10" x2="10" y2="3" stroke="currentColor" stroke-width="2" stroke-linecap="round" transform="rotate(${k * 90} 10 10)"/></svg>`;
}

function buildMsgRows() {
  const box = $('#msgs');
  box.innerHTML = '';
  for (let k = 0; k < 4; k++) {
    const row = document.createElement('div');
    row.className = 'msg';
    row.innerHTML = `<label class="deg" for="m${k}"><i>${degIcon(k)}</i>${k * 90}°</label>` +
      `<input type="text" id="m${k}" name="m${k}" spellcheck="false" placeholder="(unused)">` +
      `<span class="mode" id="mode${k}"></span>`;
    box.append(row);
    $('input', row).addEventListener('input', () => updateMode(k));
  }
}

function modeOf(s) {
  if (!s) return '';
  if (/^[0-9]+$/.test(s)) return 'numeric';
  if ([...s].every((c) => ALNUM.includes(c))) return 'alnum';
  return 'byte';
}

function updateMode(k) {
  const el = $(`#mode${k}`);
  const m = modeOf($(`#m${k}`).value);
  el.textContent = m;
  el.className = 'mode ' + m;
  el.title = m === 'byte'
    ? 'Byte mode: 8 bits per character. Uppercase letters, digits and $%*+-./: space use alphanumeric mode (5.5 bits).'
    : m ? `${m} mode` : '';
}

const radio = (name) => form.querySelector(`input[name=${name}]:checked`).value;
const num = (name) => { const v = form.elements[name].value.trim(); return v === '' ? null : Number(v); };

function readForm() {
  const msgs = [], rots = [];
  for (let k = 0; k < 4; k++) {
    const v = $(`#m${k}`).value;
    if (v !== '') { msgs.push(v); rots.push(k); }
  }
  return {
    msgs, rots,
    shape: radio('shape'), ecl: radio('ecl'), seam: radio('seam'),
    module_mm: num('module_mm') ?? 0.4,
    version: num('version'), mask: num('mask'),
    seed: num('seed') ?? 1, gap: num('gap') ?? 0.15,
    spend_ec: num('spend_ec'), outer: num('outer'), radius: num('radius'), notch: num('notch'),
    time_limit: num('time_limit') ?? 2, budget: num('budget') ?? 50000,
    kanji_filler: form.elements.kanji_filler.checked,
  };
}

// URL hash <-> form, so designs can be shared as links
const HASH_KEYS = { module_mm: 'mm', version: 'v', mask: 'mask', seed: 'seed', gap: 'gap', spend_ec: 'spend', outer: 'outer', radius: 'radius', notch: 'notch', time_limit: 'tl', budget: 'budget' };
const DEFAULTS = { module_mm: 0.4, seed: 1, gap: 0.15, time_limit: 2, budget: 50000 };

function toHash(p) {
  const q = new URLSearchParams();
  for (let k = 0; k < 4; k++) { const v = $(`#m${k}`).value; if (v) q.set(`m${k}`, v); }
  if (p.shape !== 'circle') q.set('shape', p.shape);
  if (p.ecl !== 'L') q.set('ecl', p.ecl);
  if (p.seam !== 'dark') q.set('seam', p.seam);
  for (const [f, key] of Object.entries(HASH_KEYS)) if (p[f] != null && p[f] !== DEFAULTS[f]) q.set(key, p[f]);
  if (p.kanji_filler) q.set('kanji', '1');
  return q.toString();
}

function fromHash() {
  const q = new URLSearchParams(location.hash.slice(1));
  const any = [0, 1, 2, 3].some((k) => q.has(`m${k}`));
  for (let k = 0; k < 4; k++) { $(`#m${k}`).value = any ? (q.get(`m${k}`) ?? '') : DEFAULT_MSGS[k]; updateMode(k); }
  for (const name of ['shape', 'ecl', 'seam']) {
    const v = q.get(name);
    const el = v && form.querySelector(`input[name=${name}][value="${CSS.escape(v)}"]`);
    if (el) el.checked = true;
  }
  for (const [f, key] of Object.entries(HASH_KEYS)) if (q.has(key)) form.elements[f].value = q.get(key);
  form.elements.kanji_filler.checked = q.get('kanji') === '1';
  if ([...Object.values(HASH_KEYS)].some((k) => q.has(k) && k !== 'mm') || q.has('kanji')) $('.advanced').open = true;
}

function syncShapeFields() {
  const shape = radio('shape');
  for (const el of $$('[data-shape]')) el.hidden = el.dataset.shape !== shape;
  $('#shape-hint').textContent = shape === 'plug'
    ? 'A square plug with notched corners that you lift out, turn and drop back in. Holds ~50% more.'
    : 'A round disk that spins inside the ring. Needs detents.';
}

// ---------------------------------------------------------------- generate

let design = null;
let model = '';          // JSON the worker needs to re-render the shown design
let busy = false;
let runToken = 0;

function setBusy(on) {
  busy = on;
  $('#go').disabled = on;
  $('#cancel').hidden = !on;
  resultEl.classList.toggle('busy', on);
  for (const b of $$('.dl, #cw, #ccw, #states button')) b.disabled = on || !design;
  checkStale();
}

// The shown design was made with `shownKey`; flag it when the form no longer matches.
let shownKey = null;
function paramsKey(p) {
  const q = { ...p };
  if (q.shape === 'plug') q.radius = null; else q.notch = null;   // hidden fields don't apply
  return JSON.stringify(q);
}
function checkStale() {
  const stale = !!design && shownKey !== paramsKey(readForm());
  resultEl.classList.toggle('stale', stale);
  $('#stale').hidden = !stale || busy;
}

function setStatus(html) { $('#status').innerHTML = html; }
function showError(msg) { const e = $('#error'); e.textContent = msg || ''; e.hidden = !msg; }

async function run() {
  const p = readForm();
  showError('');
  if (!p.msgs.length) { showError('Enter at least one message.'); return; }
  history.replaceState(null, '', '#' + toHash(p));
  if (busy) killWorker();
  const token = ++runToken;
  setBusy(true);
  if (!design) $('#placeholder').hidden = false;
  const log = [];
  const logEl = $('#log');
  logEl.textContent = '';
  let version = null, attempt = 0, attempts = 0;
  const t0 = performance.now();
  setStatus('<span class="spin"></span>Starting…');
  try {
    const res = await call('generate', { params: p }, (ev) => {
      if (ev.kind === 'version') { version = ev.version; attempt = 0; attempts = ev.attempts; }
      if (ev.kind === 'attempt') { attempt++; log.push(`version ${ev.version}, mask ${ev.mask}: ${ev.reason}`); }
      if (ev.kind === 'failed') log.push(`version ${ev.version}: no solution`);
      if (ev.kind === 'solved') log.push(`version ${ev.version}, mask ${ev.mask}: solved in ${ev.seconds.toFixed(2)} s`);
      if (ev.kind === 'verify') setStatus('<span class="spin"></span>Checking every position with a QR decoder…');
      else if (version) setStatus(`<span class="spin"></span>Trying version ${version} (${17 + 4 * version}×${17 + 4 * version})… ${attempt}/${attempts}`);
      logEl.textContent = log.join('\n');
    });
    show(res, p);
    const bad = res.states.filter((s) => s.msg != null && !s.ok).length;
    setStatus(bad ? `Done, but ${bad} position(s) failed verification. See below.` : `Done in ${((performance.now() - t0) / 1000).toFixed(1)} s. All positions verified.`);
  } catch (e) {
    if (token !== runToken) return;      // superseded by a newer run
    if (e.message === 'cancelled') { setStatus('Cancelled.'); }
    else { setStatus(''); showError(e.message); }
    if (!design) $('#placeholder').hidden = true;
  } finally {
    if (token === runToken) setBusy(false);
  }
}

let urls = [];
function svgUrl(svg) { const u = URL.createObjectURL(new Blob([svg], { type: 'image/svg+xml' })); urls.push(u); return u; }

function shade(g) { return `rgb(${g},${g},${g})`; }

function show(res, params) {
  design = res;
  shownKey = paramsKey(params);
  model = JSON.stringify(res.model);
  for (const u of urls) URL.revokeObjectURL(u);
  urls = [];
  const C = res.geometry.canvas_mm;
  const r = res.geometry.outer * res.module_mm;
  backing.src = svgUrl(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${C} ${C}"><circle cx="${C / 2}" cy="${C / 2}" r="${r}" fill="${shade(res.gap_shade)}"/></svg>`);
  ring.src = svgUrl(res.ring_preview);
  diskImg.src = svgUrl(res.disk_preview);
  stage.classList.toggle('plug', res.shape === 'plug');
  $('#placeholder').hidden = true;
  $('#drag-hint').firstChild.textContent = res.shape === 'plug'
    ? 'Grab the plug to lift and turn it. Let go to drop it into the nearest slot. '
    : 'Drag the disk to turn it. It clicks into place every 90°. ';

  rot = 0;
  setRot(0, false);
  disk.classList.remove('lifted');

  // states
  const ol = $('#states');
  ol.innerHTML = '';
  for (const s of res.states) {
    const li = document.createElement('li');
    const status = s.msg == null ? '' : s.ok ? '<span class="ok" title="Decoded by a QR reader">✓ verified</span>'
      : `<span class="bad" title="${esc(s.check || 'decoded: ' + JSON.stringify(s.decoded))}">✗ failed</span>`;
    li.innerHTML = `<button type="button"><span class="deg">${s.rot * 90}°</span>` +
      (s.msg == null ? '<span class="m empty">unused position</span>' : `<span class="m">${esc(s.msg)}</span>`) + status + '</button>';
    $('button', li).addEventListener('click', () => turnTo(s.rot));
    ol.append(li);
  }

  // facts
  const fmt = (x) => x.toFixed(1);
  const facts = [
    ['QR version', `${res.version} <small>(${res.size}×${res.size})</small>`],
    ['Tag diameter', `${fmt(res.diameter_mm)} mm`],
    [res.shape === 'plug' ? 'Plug' : 'Disk', res.shape === 'plug' ? `${fmt(res.inner_mm)} mm square` : `Ø ${fmt(res.inner_mm)} mm`],
    ['EC level', `${res.ecl} <small>mask ${res.mask}</small>`],
    ['Damage tolerance', `${res.ec_left} of ${res.ec_total} <small>codewords/block</small>`],
  ];
  $('#facts').innerHTML = facts.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join('');

  xray.load(res);
  $('#cli').textContent = cliCommand(params, res);
  $('#summary').textContent = res.summary;
  showState();
}

function esc(s) { return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]); }

function shq(s) { return /^[A-Za-z0-9_./:=,+-]+$/.test(s) ? s : `'${s.replace(/'/g, `'\\''`)}'`; }

function cliCommand(p, res) {
  const a = ['qrdial'];
  for (const m of p.msgs) a.push('-m', shq(m));
  const defRots = { 1: '0', 2: '0,2', 3: '0,1,2', 4: '0,1,2,3' }[p.msgs.length];
  if (p.rots.join(',') !== defRots) a.push('--rot', p.rots.join(','));
  if (p.shape !== 'circle') a.push('--shape', p.shape);
  if (p.ecl !== 'L') a.push('-e', p.ecl);
  if (p.seam !== 'dark') a.push('--seam', p.seam);
  // pin version + mask so the CLI goes straight to this design
  a.push('-v', res.version, '--mask', res.mask);
  if (p.seed !== 1) a.push('--seed', p.seed);
  if (p.gap !== 0.15) a.push('--gap', p.gap);
  if (p.module_mm !== 0.4) a.push('--module-mm', p.module_mm);
  if (p.spend_ec != null) a.push('--spend-ec', p.spend_ec);
  if (p.outer != null) a.push('--outer', p.outer);
  if (p.radius != null && p.shape === 'circle') a.push('--radius', p.radius);
  if (p.notch != null && p.shape === 'plug') a.push('--notch', p.notch);
  if (p.time_limit !== 2) a.push('--time-limit', p.time_limit);
  if (p.budget !== 50000) a.push('--budget', p.budget);
  if (p.kanji_filler) a.push('--kanji-filler');
  return a.join(' ');
}

// ---------------------------------------------------------------- the dial

let rot = 0;            // displayed rotation of the disk, degrees clockwise (unbounded)
let drag = null;
let lastDetent = 0;

const mod4 = (n) => ((n % 4) + 4) % 4;
const nearest = (deg) => Math.round(deg / 90) * 90;
const isPlug = () => design?.shape === 'plug';

function setRot(deg, settle) {
  disk.classList.toggle('settle', !!settle);
  disk.style.transform = `rotate(${deg}deg)`;
  const norm = ((deg % 360) + 360) % 360;
  stage.setAttribute('aria-valuenow', String(Math.round(norm)));
  stage.setAttribute('aria-valuetext', `${Math.round(norm)}°`);
}

// Pull the disk towards the nearest detent so it feels like it clicks in.
function magnet(raw) {
  const n = nearest(raw), d = raw - n;
  if (Math.abs(d) >= MAGNET) return raw;
  return n + Math.sign(d) * MAGNET * Math.pow(Math.abs(d) / MAGNET, 2.2);
}

let actx = null;
function tick(strong) {
  navigator.vibrate?.(strong ? 18 : 8);
  stage.classList.remove('click'); void stage.offsetWidth; stage.classList.add('click');
  if (!$('#sound').checked) return;
  try {
    actx ??= new AudioContext();
    const t = actx.currentTime;
    const len = Math.floor(actx.sampleRate * 0.025);
    const buf = actx.createBuffer(1, len, actx.sampleRate);
    const ch = buf.getChannelData(0);
    for (let i = 0; i < len; i++) ch[i] = (Math.random() * 2 - 1) * Math.pow(1 - i / len, 6);
    const src = actx.createBufferSource();
    src.buffer = buf;
    const bp = actx.createBiquadFilter();
    bp.type = 'bandpass'; bp.frequency.value = strong ? 1400 : 3200; bp.Q.value = 2;
    const g = actx.createGain();
    g.gain.value = strong ? 0.9 : 0.5;
    src.connect(bp).connect(g).connect(actx.destination);
    src.start(t);
  } catch { /* no audio, no problem */ }
}

function pointerAngle(e) {
  const r = stage.getBoundingClientRect();
  const x = e.clientX - (r.left + r.width / 2), y = e.clientY - (r.top + r.height / 2);
  return { a: Math.atan2(y, x) * 180 / Math.PI, d: Math.hypot(x, y) };
}

stage.addEventListener('pointerdown', (e) => {
  if (!design || busy || (e.pointerType === 'mouse' && e.button !== 0) || e.target.closest('button')) return;
  e.preventDefault();
  stage.setPointerCapture(e.pointerId);
  const { a } = pointerAngle(e);
  drag = { id: e.pointerId, last: a, raw: rot };
  lastDetent = nearest(rot);
  stage.classList.add('dragging');
  xray.leave();
  disk.classList.remove('settle');
  if (isPlug()) { disk.classList.add('lifted'); tick(false); }
});

stage.addEventListener('pointermove', (e) => {
  if (!drag) { xray.pointer(e); return; }
  if (e.pointerId !== drag.id) return;
  const { a, d } = pointerAngle(e);
  if (d < 10) { drag.last = a; return; }     // too close to the centre to get a stable angle
  let delta = a - drag.last;
  if (delta > 180) delta -= 360; else if (delta < -180) delta += 360;
  drag.last = a;
  drag.raw += delta;
  rot = isPlug() ? drag.raw : magnet(drag.raw);
  setRot(rot, false);
  if (!isPlug()) {
    const n = nearest(drag.raw);
    if (Math.abs(drag.raw - n) < 3 && n !== lastDetent) { lastDetent = n; tick(false); }
  }
  liveDecode(rot);
});

function endDrag(e) {
  if (!drag || e.pointerId !== drag.id) return;
  const raw = drag.raw;
  drag = null;
  stage.classList.remove('dragging');
  settleTo(nearest(raw), true);
}
stage.addEventListener('pointerup', endDrag);
stage.addEventListener('pointerleave', () => xray.leave());
stage.addEventListener('pointercancel', endDrag);

function settleTo(n, fromDrag) {
  rot = n;
  setRot(n, true);
  disk.classList.remove('lifted');
  if (isPlug()) setTimeout(() => tick(true), 230);        // drops into its slot
  else if (!fromDrag) setTimeout(() => tick(false), 200); // button/key turn: click when it arrives
  else if (n !== lastDetent) tick(false);                 // released before it clicked in
  lastDetent = n;
  showState(true);
}

// Turn by whole quarter turns (buttons, keys, state list).
function turnTo(k) {
  if (!design || busy) return;
  const cur = mod4(nearest(rot) / 90);
  let steps = mod4(k - cur);
  if (steps === 3) steps = -1;
  turnBy(steps);
}

function turnBy(steps) {
  if (!design || busy || steps === 0) return;
  const target = nearest(rot) + steps * 90;
  if (isPlug()) {
    disk.classList.remove('settle');
    disk.classList.add('lifted');
    setTimeout(() => settleTo(target, false), 170);
  } else {
    settleTo(target, false);
  }
}

$('#cw').addEventListener('click', () => turnBy(1));
$('#ccw').addEventListener('click', () => turnBy(-1));
stage.addEventListener('keydown', (e) => {
  const map = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 };
  if (e.key in map) { e.preventDefault(); turnBy(map[e.key]); }
  if (e.key === 'Home') { e.preventDefault(); turnTo(0); }
});

function showState(animated) {
  if (!design) return;
  const k = mod4(nearest(rot) / 90);
  xray.setState(k, animated ? 340 : 0);
  $$('#states li').forEach((li, i) => li.classList.toggle('active', i === k));
  const s = design.states[k];
  setReads(s.decoded);
}

function setReads(list) {
  const box = $('#reads');
  const got = list && list.length ? list.join(' · ') : null;
  box.classList.toggle('none', !got);
  $('#reads-text').textContent = got ?? 'nothing';
}

// Decode what a camera would see at the current (possibly in-between) angle, throttled to one at a time.
let decodeWant = null, decoding = false;
function liveDecode(angle) {
  decodeWant = angle;
  if (!decoding) pumpDecode();
}
async function pumpDecode() {
  if (decodeWant == null || busy) return;
  const a = decodeWant;
  decodeWant = null;
  decoding = true;
  try {
    const got = await call('decode', { model, angle: a });
    if (drag) setReads(got);
  } catch { /* ignore */ }
  decoding = false;
  if (drag) pumpDecode(); else decodeWant = null;
}

// ---------------------------------------------------------------- downloads

function saveBlob(blob, name) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 4000);
}

async function grayCanvas(angle, parts) {
  const buf = await call('render', { model, angle, ppm: PNG_PPM, parts });
  const w = Math.round(Math.sqrt(buf.length));
  const c = document.createElement('canvas');
  c.width = c.height = w;
  const ctx = c.getContext('2d');
  const img = ctx.createImageData(w, w);
  for (let i = 0; i < buf.length; i++) {
    const v = buf[i];
    img.data[4 * i] = img.data[4 * i + 1] = img.data[4 * i + 2] = v;
    img.data[4 * i + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
  return c;
}

const toPng = (c) => new Promise((res) => c.toBlob(res, 'image/png'));

async function download(name, btn) {
  if (!design || busy) return;
  btn.disabled = true;
  try {
    if (name === 'ring.svg') return saveBlob(new Blob([design.ring_svg], { type: 'image/svg+xml' }), name);
    if (name === 'disk.svg') return saveBlob(new Blob([design.disk_svg], { type: 'image/svg+xml' }), name);
    let canvas;
    const m = name.match(/^state(\d)\.png$/);
    if (m) canvas = await grayCanvas(Number(m[1]) * 90, 0);
    else if (name === 'ring.png') canvas = await grayCanvas(0, 1);
    else if (name === 'disk.png') canvas = await grayCanvas(0, 2);
    else if (name === 'states.png') {
      const parts = [];
      for (let k = 0; k < 4; k++) parts.push(await grayCanvas(k * 90, 0));
      const w = parts[0].width;
      canvas = document.createElement('canvas');
      canvas.width = canvas.height = 2 * w + 10;
      const ctx = canvas.getContext('2d');
      ctx.fillStyle = shade(200);
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      parts.forEach((p, i) => ctx.drawImage(p, (i % 2) * (w + 10), Math.floor(i / 2) * (w + 10)));
    }
    saveBlob(await toPng(canvas), name);
  } catch (e) {
    showError(`Download failed: ${e.message}`);
  } finally {
    btn.disabled = busy || !design;
  }
}

for (const b of $$('.dl')) b.addEventListener('click', () => download(b.dataset.dl, b));

$('#copy-cli').addEventListener('click', async (e) => {
  try { await navigator.clipboard.writeText($('#cli').textContent); e.target.textContent = 'Copied'; }
  catch { e.target.textContent = 'Select & copy'; }
  setTimeout(() => { e.target.textContent = 'Copy'; }, 1500);
});

// ---------------------------------------------------------------- behind the scenes

const xray = createXray({ stage, panel: $('#xr-panel'), onTurnTo: (k) => turnTo(k) });
for (const el of $$('input[name=lens]')) el.addEventListener('change', () => xray.setLens(el.value));

// ---------------------------------------------------------------- init

function sourceLink() {
  const link = $('#source-link');
  const m = location.hostname.match(/^([^.]+)\.github\.io$/i);
  const repo = location.pathname.split('/').filter(Boolean)[0];
  if (m && repo) link.href = `https://github.com/${m[1]}/${repo}`;
  else if (!link.getAttribute('href')) link.hidden = true;
}

buildMsgRows();
fromHash();
syncShapeFields();
sourceLink();
for (const el of $$('input[name=shape]')) el.addEventListener('change', syncShapeFields);
$('#dice').addEventListener('click', () => { form.elements.seed.value = Math.floor(Math.random() * 1e6); checkStale(); });
form.addEventListener('input', checkStale);
form.addEventListener('change', checkStale);
$('#regen').addEventListener('click', () => run());
$('#cancel').addEventListener('click', () => { killWorker(); });
form.addEventListener('submit', (e) => { e.preventDefault(); run(); });
form.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.matches('input[type=text], input[type=number]')) { e.preventDefault(); run(); } });
window.addEventListener('hashchange', () => { fromHash(); syncShapeFields(); run(); });
setBusy(false);
run();
