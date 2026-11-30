//! Message planner.
//!
//! Every state's bitstream starts at the same place (bottom-right corner), and any bit that lands
//! on a ring/seam cell is physically shared by all states. So all *active* messages must emit
//! identical bits at shared positions. We do that with identical zero-length segments ("fillers"),
//! and let each message put its real segments in the private (disk) stretches, where a small DP
//! picks segment splits/modes/fillers that also respect bits already pinned by other states
//! (rotated timing lines, other messages' bits on rotated disk cells, ...).

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum M { Num, Alnum, Byte, Kanji }

const ALNUM: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

fn count_bits(m: M, ver: u8) -> usize {
    let t = if ver <= 9 { 0 } else if ver <= 26 { 1 } else { 2 };
    match m { M::Num => [10, 12, 14][t], M::Alnum => [9, 11, 13][t], M::Byte => [8, 16, 16][t], M::Kanji => [8, 10, 12][t] }
}
fn mode_ind(m: M) -> u32 { match m { M::Num => 1, M::Alnum => 2, M::Byte => 4, M::Kanji => 8 } }
fn push(v: u32, n: usize, out: &mut Vec<bool>) { for i in (0..n).rev() { out.push((v >> i) & 1 == 1); } }

pub fn segment(m: M, s: &[u8], ver: u8) -> Option<Vec<bool>> {
    let mut b = Vec::new();
    match m {
        M::Num if !s.iter().all(|c| c.is_ascii_digit()) => return None,
        M::Alnum if !s.iter().all(|c| ALNUM.contains(c)) => return None,
        M::Kanji if !s.is_empty() => return None,
        _ => {}
    }
    if s.len() >= 1 << count_bits(m, ver) { return None; }
    push(mode_ind(m), 4, &mut b);
    push(s.len() as u32, count_bits(m, ver), &mut b);
    match m {
        M::Num => for ch in s.chunks(3) {
            let v = ch.iter().fold(0u32, |a, &c| a * 10 + (c - b'0') as u32);
            push(v, [0, 4, 7, 10][ch.len()], &mut b);
        },
        M::Alnum => for ch in s.chunks(2) {
            let i = |c: u8| ALNUM.iter().position(|&x| x == c).unwrap() as u32;
            if ch.len() == 2 { push(i(ch[0]) * 45 + i(ch[1]), 11, &mut b) } else { push(i(ch[0]), 6, &mut b) }
        },
        M::Byte => for &c in s { push(c as u32, 8, &mut b); },
        M::Kanji => {}
    }
    Some(b)
}

pub struct Ctx {
    pub ver: u8,
    pub cap: usize,
    /// data-bit position lands on a cell shared by all states (ring or seam)
    pub shared: Vec<bool>,
    /// [message][t] -> variable id
    pub var: Vec<Vec<usize>>,
    /// mask bit at data position t (same cell for every state)
    pub mask: Vec<bool>,
    pub fillers: Vec<Vec<bool>>,
}

impl Ctx {
    #[inline]
    fn ok(&self, k: usize, t: usize, bit: bool, c: &[Option<bool>]) -> bool {
        c[self.var[k][t]].map_or(true, |v| v == bit ^ self.mask[t])
    }
    fn fits(&self, k: usize, t: usize, bits: &[bool], c: &[Option<bool>]) -> bool {
        bits.iter().enumerate().all(|(j, &b)| self.ok(k, t + j, b, c))
    }
    fn commit(&self, k: usize, t: usize, bits: &[bool], c: &mut [Option<bool>]) -> bool {
        for (j, &b) in bits.iter().enumerate() {
            let v = self.var[k][t + j];
            let want = b ^ self.mask[t + j];
            match c[v] { Some(x) if x != want => return false, _ => c[v] = Some(want) }
        }
        true
    }
}

/// best[pos - t0][i] = Some((prev_pos, prev_i, segment bits))
struct Dp { t0: usize, best: Vec<Vec<Option<(usize, usize, Vec<bool>)>>> }

fn run_dp(ctx: &Ctx, k: usize, msg: &[u8], i0: usize, t0: usize, t1: usize, c: &[Option<bool>]) -> Dp {
    let w = t1 - t0;
    let n = msg.len();
    let mut best: Vec<Vec<Option<(usize, usize, Vec<bool>)>>> = vec![vec![None; n + 1]; w + 1];
    best[0][i0] = Some((usize::MAX, usize::MAX, vec![]));
    let modes = [M::Num, M::Alnum, M::Byte];
    for p in 0..=w {
        for i in i0..=n {
            if best[p][i].is_none() { continue; }
            let pos = t0 + p;
            for f in &ctx.fillers {
                if p + f.len() <= w && best[p + f.len()][i].is_none() && ctx.fits(k, pos, f, c) {
                    best[p + f.len()][i] = Some((pos, i, f.clone()));
                }
            }
            for j in i + 1..=n {
                let mut any = false;
                for &m in &modes {
                    let Some(seg) = segment(m, &msg[i..j], ctx.ver) else { continue };
                    if p + seg.len() > w { continue; }
                    any = true;
                    let q = p + seg.len();
                    if best[q][j].is_none() && ctx.fits(k, pos, &seg, c) {
                        best[q][j] = Some((pos, i, seg));
                    }
                }
                if !any && (j - i) * 4 + 16 > w - p { break; }
            }
        }
    }
    Dp { t0, best }
}

/// Bits from window start to (pos, i), in order.
fn path(dp: &Dp, mut pos: usize, mut i: usize) -> Vec<bool> {
    let mut parts = Vec::new();
    while let Some((pp, pi, seg)) = &dp.best[pos - dp.t0][i] {
        if *pp == usize::MAX { break; }
        parts.push(seg.clone());
        pos = *pp; i = *pi;
    }
    parts.reverse();
    parts.concat()
}

pub struct PlanStats { pub filler_bits: usize }

struct Search<'a> {
    ctx: &'a Ctx,
    msgs: &'a [Vec<u8>],
    c: &'a mut Vec<Option<bool>>,
    log: Vec<usize>,
    idx: Vec<usize>,
    done: Vec<bool>,
    streams: Vec<Vec<bool>>,
    memo: std::collections::HashSet<(usize, Vec<usize>, Vec<bool>)>,
    nodes: usize,
    budget: usize,
    filler_bits: usize,
    deadline: std::time::Instant,
}

impl<'a> Search<'a> {
    fn commit(&mut self, k: usize, t: usize, bits: &[bool]) -> bool {
        if t + bits.len() > self.ctx.cap { return false; }
        for (j, &b) in bits.iter().enumerate() {
            let v = self.ctx.var[k][t + j];
            let want = b ^ self.ctx.mask[t + j];
            match self.c[v] { Some(x) if x != want => return false, Some(_) => {}, None => { self.c[v] = Some(want); self.log.push(v); } }
        }
        true
    }
    fn undo(&mut self, mark: usize) { while self.log.len() > mark { let v = self.log.pop().unwrap(); self.c[v] = None; } }

    /// Apply per-message bit blocks at t (all-or-nothing), recurse to `next`.
    fn step(&mut self, t: usize, blocks: &[(usize, Vec<bool>, usize, bool)], next: usize) -> bool {
        // blocks: (msg, bits, new_idx, finishes)
        let mark = self.log.len();
        let saved: Vec<(usize, usize, usize, bool)> = blocks.iter().map(|b| (b.0, self.streams[b.0].len(), self.idx[b.0], self.done[b.0])).collect();
        let mut ok = true;
        for (k, bits, _, _) in blocks { if !self.commit(*k, t, bits) { ok = false; break; } }
        if ok {
            for (k, bits, ni, fin) in blocks { self.streams[*k].extend(bits.iter().copied()); self.idx[*k] = *ni; self.done[*k] |= *fin; }
            if self.dfs(next) { return true; }
            for &(k, sl, si, sd) in &saved { self.streams[k].truncate(sl); self.idx[k] = si; self.done[k] = sd; }
        }
        self.undo(mark);
        false
    }

    fn dfs(&mut self, t: usize) -> bool {
        let r = self.msgs.len();
        if self.done.iter().all(|&d| d) { return true; }
        self.nodes += 1;
        if self.nodes % 64 == 0 && std::time::Instant::now() > self.deadline { self.nodes = self.budget + 1; }
        if self.nodes > self.budget || t >= self.ctx.cap { return false; }
        let key = (t, self.idx.clone(), self.done.clone());
        if self.memo.contains(&key) { return false; }
        let active: Vec<usize> = (0..r).filter(|&k| !self.done[k]).collect();
        // capacity prune: each remaining char needs >= ~5.5 bits (+ terminator)
        let need = active.iter().map(|&k| ((self.msgs[k].len() - self.idx[k]) * 7 + 1) / 2).max().unwrap_or(0) + 4;
        if t + need > self.ctx.cap { self.memo.insert(key); return false; }
        let finishable: Vec<usize> = active.iter().copied().filter(|&k| self.idx[k] == self.msgs[k].len()).collect();
        // 1. finish whoever can
        if !finishable.is_empty() {
            let tb = 4.min(self.ctx.cap - t);
            let blocks: Vec<_> = finishable.iter().map(|&k| (k, vec![false; tb], self.idx[k], true)).collect();
            if self.step(t, &blocks, t) { return true; }
        }
        // after a partial finish we stay at the same t for the others: the step above recursed with t unchanged
        // 2. aligned segments (same mode & length for every active message)
        if finishable.is_empty() {
            let maxn = active.iter().map(|&k| self.msgs[k].len() - self.idx[k]).min().unwrap();
            for n in (1..=maxn).rev() {
                for m in [M::Alnum, M::Num, M::Byte] {
                    let segs: Option<Vec<Vec<bool>>> = active.iter().map(|&k| segment(m, &self.msgs[k][self.idx[k]..self.idx[k] + n], self.ctx.ver)).collect();
                    let Some(segs) = segs else { continue };
                    let l = segs[0].len();
                    if t + l > self.ctx.cap { continue; }
                    let blocks: Vec<_> = active.iter().zip(segs).map(|(&k, s)| (k, s, self.idx[k] + n, false)).collect();
                    if self.step(t, &blocks, t + l) { return true; }
                    if self.nodes > self.budget { return false; }
                }
            }
        }
        // 3. independent fill of a fully private stretch up to a common boundary
        if !self.ctx.shared[t] {
            if let Some((b, blocks)) = self.window(t, &active) {
                if self.step(t, &blocks, b) { return true; }
            }
        }
        // 4. identical filler
        for fi in 0..self.ctx.fillers.len() {
            let f = self.ctx.fillers[fi].clone();
            let blocks: Vec<_> = active.iter().map(|&k| (k, f.clone(), self.idx[k], false)).collect();
            self.filler_bits += f.len();
            if self.step(t, &blocks, t + f.len()) { return true; }
            self.filler_bits -= f.len();
            if self.nodes > self.budget { return false; }
        }
        self.memo.insert(key);
        false
    }

    /// Per-message DP over the private run starting at t; pick a common end b maximizing progress.
    /// Messages are planned one after another against the commits of the previous ones.
    fn window(&mut self, t: usize, active: &[usize]) -> Option<(usize, Vec<(usize, Vec<bool>, usize, bool)>)> {
        let t1 = (t..self.ctx.cap).find(|&x| self.ctx.shared[x]).unwrap_or(self.ctx.cap);
        if t1 - t < 12 { return None; }
        let dps: Vec<Dp> = active.iter().map(|&k| run_dp(self.ctx, k, &self.msgs[k], self.idx[k], t, t1, self.c)).collect();
        let mut best = (0usize, 0usize);
        for p in 1..=(t1 - t) {
            let mut tot = 0;
            let mut ok = true;
            for (a, &k) in active.iter().enumerate() {
                match (self.idx[k]..=self.msgs[k].len()).rev().find(|&i| dps[a].best[p][i].is_some()) { Some(i) => tot += i - self.idx[k], None => { ok = false; break } }
            }
            if ok && tot > 0 && tot >= best.1 { best = (p, tot); }
        }
        if best.1 == 0 { return None; }
        let b = t + best.0;
        // sequential re-plan against accumulated commits (dry run on a scratch copy)
        let mut scratch = self.c.clone();
        let mut blocks = Vec::new();
        for &k in active {
            let dp = run_dp(self.ctx, k, &self.msgs[k], self.idx[k], t, b, &scratch);
            let i = (self.idx[k]..=self.msgs[k].len()).rev().find(|&i| dp.best[b - t][i].is_some())?;
            let bits = path(&dp, b, i);
            if !self.ctx.commit(k, t, &bits, &mut scratch) { return None; }
            blocks.push((k, bits, i, false));
        }
        Some((b, blocks))
    }
}

pub fn plan(ctx: &Ctx, msgs: &[Vec<u8>], c: &mut Vec<Option<bool>>, budget: usize, limit: std::time::Duration) -> Result<(Vec<Vec<bool>>, PlanStats), String> {
    let r = msgs.len();
    let mut s = Search { ctx, msgs, c, log: vec![], idx: vec![0; r], done: vec![false; r], streams: vec![vec![]; r], memo: Default::default(), nodes: 0, budget, filler_bits: 0, deadline: std::time::Instant::now() + limit };
    if s.dfs(0) {
        let st = PlanStats { filler_bits: s.filler_bits };
        Ok((s.streams, st))
    } else if s.nodes > budget {
        Err(format!("search budget/time exhausted ({} nodes)", s.nodes))
    } else {
        Err(format!("no placement exists ({} nodes searched)", s.nodes))
    }
}

pub fn fillers(ver: u8, kanji: bool) -> Vec<Vec<bool>> {
    let mut ms = vec![M::Num, M::Alnum, M::Byte];
    if kanji { ms.push(M::Kanji); }
    ms.into_iter().map(|m| segment(m, &[], ver).unwrap()).collect()
}
