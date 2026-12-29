//! How warm the filled zones of a net run. A zone is not a track: where it is narrow it heats, and the wide copper on either side
//! carries that heat off. So the heat is followed through the same squares as the current (`supply.rs`): each square makes its part,
//! passes it on to its neighbours as copper does, and gives it off to the board as a track as wide as the zone is there would by
//! IPC-2221. A long neck then comes out as warm as such a track, a short one cooler, and never warmer than its narrowest place alone.
use super::geom::Pt;
use super::polygon::boundary;
use super::supply::{ampacity, rise, settle, Copper, Hot, Solved, What, RHO};
use super::Z;

/// What copper conducts of heat, W/(mm·K).
const HEAT: f64 = 0.385;
/// The most squares whose width is measured on the outline itself, not in squares.
const MEASURED: usize = 4000;
const NONE: usize = usize::MAX;

/// A zone's squares: their nodes, row by row.
pub struct Sheet<'a> { pub layer: usize, pub poly: &'a [Pt], pub at: (f64, f64), pub nx: usize, pub ny: usize, pub cell: Vec<usize>, /* which of the net's resistors are this zone's */ pub parts: std::ops::Range<usize> }

/// The straight line across the copper through `p`, along `(ux, uy)`: how far the outline is one way and the other.
fn chord(edge: &[(Pt, Pt)], p: (f64, f64), u: (f64, f64)) -> Option<(f64, f64)> {
    let f = |v: Z| v as f64 / 1e6;
    let (mut lo, mut hi) = (f64::MAX, f64::MAX);
    for (a, b) in edge {
        let (ax, ay, bx, by) = (f(a.x) - p.0, f(a.y) - p.1, f(b.x) - p.0, f(b.y) - p.1);
        let (da, db) = (ax * u.1 - ay * u.0, bx * u.1 - by * u.0);
        if (da > 0.0) == (db > 0.0) { continue }
        let w = da / (da - db);
        let s = (ax + (bx - ax) * w) * u.0 + (ay + (by - ay) * w) * u.1;
        if s >= 0.0 { hi = hi.min(s) } else { lo = lo.min(-s) }
    }
    (lo < f64::MAX && hi < f64::MAX).then_some((lo, hi))
}
/// How wide the copper's narrowest place is on the best way from `a` to `b`, some two squares of `h` apart: the widest disc that can
/// be moved from one to the other. None when it cannot be done near them, or both are the same piece without a neck.
fn passage(edge: &[(Pt, Pt)], a: (f64, f64), b: (f64, f64), h: f64) -> Option<f64> {
    const N: usize = 72;
    let f = |v: Z| v as f64 / 1e6;
    let m = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let half = ((a.0 - b.0).abs().max((a.1 - b.1).abs()) / 2.0 + h).max(1.5 * h);
    let step = 2.0 * half / N as f64;
    let near: Vec<[f64; 4]> = edge.iter().map(|(p, q)| [f(p.x) - m.0, f(p.y) - m.1, f(q.x) - m.0, f(q.y) - m.1]).filter(|e| e[0].min(e[2]) < 2.0 * half && e[0].max(e[2]) > -2.0 * half && e[1].min(e[3]) < 2.0 * half && e[1].max(e[3]) > -2.0 * half).collect();
    let at = |k: usize| (((k % N) as f64 + 0.5) * step - half, ((k / N) as f64 + 0.5) * step - half);
    // where each row crosses the outline
    let rows: Vec<Vec<f64>> = (0..N).map(|j| { let y = at(j * N).1; edge.iter().filter_map(|(p, q)| { let (py, qy) = (f(p.y) - m.1, f(q.y) - m.1); ((py <= y) != (qy <= y)).then(|| f(p.x) - m.0 + (f(q.x) - f(p.x)) * (y - py) / (qy - py)) }).collect() }).collect();
    // how far each place is from the outline: nothing outside the copper
    let room: Vec<f64> = (0..N * N).map(|k| {
        let p = at(k);
        if rows[k / N].iter().filter(|x| **x < p.0).count() % 2 == 0 { return 0.0 }
        near.iter().map(|e| { let d = (e[2] - e[0], e[3] - e[1]); let k = (((p.0 - e[0]) * d.0 + (p.1 - e[1]) * d.1) / (d.0 * d.0 + d.1 * d.1).max(1e-18)).clamp(0.0, 1.0); (e[0] + k * d.0 - p.0).hypot(e[1] + k * d.1 - p.1) }).fold(half, f64::min)
    }).collect();
    // from the place nearest to `a` outwards, always on from the roomiest reached
    let nearest = |c: (f64, f64)| (0..N * N).filter(|k| room[*k] > 0.0).min_by(|x, y| { let d = |k: usize| { let p = at(k); (p.0 + m.0 - c.0).hypot(p.1 + m.1 - c.1) }; d(*x).total_cmp(&d(*y)) });
    // a square's middle may lie at an edge of the copper: from there to the middle of it. The two meet when there is no neck
    let middle = |mut k: usize| loop {
        let (i, j) = ((k % N) as i64, (k / N) as i64);
        let up = (-1..=1).flat_map(|dj| (-1..=1).map(move |di| (i + di, j + dj))).filter(|(i, j)| (0..N as i64).contains(i) && (0..N as i64).contains(j)).map(|(i, j)| j as usize * N + i as usize).max_by(|x, y| room[*x].total_cmp(&room[*y]));
        match up { Some(q) if room[q] > room[k] + 1e-9 => k = q, _ => break k }
    };
    let (from, to) = (middle(nearest(a)?), middle(nearest(b)?));
    if from == to { return None }
    let um = |v: f64| (v * 1e6) as u64;
    let (mut best, mut heap) = (vec![0u64; N * N], std::collections::BinaryHeap::from([(um(room[from]), from)]));
    let mut least = room[from].min(room[to]);
    while let Some((w, k)) = heap.pop() {
        if best[k] > 0 { continue }
        best[k] = w.max(1); least = least.min(w as f64 / 1e6);
        if k == to { break }
        for q in [(k % N > 0).then(|| k - 1), (k % N + 1 < N).then_some(k + 1), (k >= N).then(|| k - N), (k + N < N * N).then_some(k + N)].into_iter().flatten() { if best[q] == 0 && room[q] > 0.0 { heap.push((um(room[q]).min(w), q)) } }
    }
    (best[to] > 0).then_some(2.0 * least + step)
}
/// How much of the warming of a long neck is left in one this long, its ends held cool by the copper there (a fin's formula).
pub fn short(len: f64, t: f64, width: f64, amps: f64, long: f64) -> f64 {
    if long <= 0.0 { return 0.0 }
    let loss = amps * amps * RHO / (width * t) / long; // W per mm of it and degree
    1.0 - 1.0 / (len / 2.0 * (loss / (HEAT * t * width)).sqrt()).cosh()
}

impl Copper<'_> {
    /// The places of the net's zones that its currents warm by `least` °C or more, each hill of heat once.
    pub fn zones(&self, done: &Solved, least: f64) -> Vec<Hot> {
        let mut out: Vec<Hot> = self.sheets.iter().flat_map(|s| self.sheet(s, done, least)).collect();
        out.sort_by(|a, b| b.rise.total_cmp(&a.rise).then(a.at.cmp(&b.at)));
        out
    }
    fn sheet(&self, x: &Sheet, done: &Solved, least: f64) -> Vec<Hot> {
        let (h, nx, ny, n) = (self.cell, x.nx, x.ny, x.cell.len());
        let t = self.left.copper(self.b, x.layer);
        let inner = x.layer > 0 && x.layer + 1 < self.b.layers.len();
        let Some(first) = x.cell.iter().filter(|c| **c != NONE).min().copied() else { return vec![] };
        let last = x.cell.iter().filter(|c| **c != NONE).max().copied().unwrap_or(first);
        let mut of = vec![NONE; last - first + 1];
        for (s, c) in x.cell.iter().enumerate() { if *c != NONE { of[c - first] = s } }
        let square = |node: usize| node.checked_sub(first).and_then(|k| of.get(k)).copied().filter(|s| *s != NONE);
        let mid = |s: usize| (x.at.0 + ((s % nx) as f64 + 0.5) * h, x.at.1 + ((s / nx) as f64 + 0.5) * h);
        let point = |p: (f64, f64)| Pt { x: (p.0 * 1e6) as Z, y: (p.1 * 1e6) as Z };
        // the current in each square (A per mm across it), and what is joined over a neck thinner than a square
        let (mut flow, mut thin) = (vec![(0.0f64, 0.0f64); n], vec![]);
        for (a, b, g, what) in &self.parts[x.parts.clone()] {
            let (What::Plane, Some(p), Some(q)) = (what, square(*a), square(*b)) else { continue };
            let amps = (done.volts[*a] - done.volts[*b]) * g;
            if !amps.is_finite() { continue }
            if q == p + 1 && q % nx != 0 { for s in [p, q] { flow[s].0 += amps / 2.0 / h } } else if q == p + nx { for s in [p, q] { flow[s].1 += amps / 2.0 / h } } else { thin.push((p, q, amps.abs())) }
        }
        let size = |s: usize| flow[s].0.hypot(flow[s].1);
        let top = (0..n).map(size).fold(0.0, f64::max);
        let edge = std::cell::OnceCell::new();
        let edge = || edge.get_or_init(|| boundary(x.poly)).as_slice();
        let mut out = vec![];
        for (p, q, amps) in thin {
            let (a, b) = (mid(p), mid(q));
            // (as narrow as fabs make copper, it would still be cool)
            if rise(amps, 0.1 * t, inner) < least { continue }
            if self.b.clock.spent() { return out }
            // (none: no neck here, or the copper goes another way round and what runs here is not known)
            let Some(w) = passage(edge(), a, b, h) else { continue };
            let w = w.min(2.0 * h);
            let long = rise(amps, w * t, inner);
            let warm = long * short((a.0 - b.0).hypot(a.1 - b.1), t, w, amps, long);
            if warm >= least { out.push(Hot { rise: warm, amps, width: w, layer: x.layer, via: false, zone: true, at: point(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)), section: w * t }) }
        }
        if top <= 0.0 { return out }
        // how wide the copper is across the current at each square, in squares, and how much runs through there
        let copper = |p: (f64, f64)| -> Option<usize> { let (i, j) = ((p.0 - x.at.0) / h, (p.1 - x.at.1) / h); if i < 0.0 || j < 0.0 { return None } let (i, j) = (i as usize, j as usize); (i < nx && j < ny && x.cell[j * nx + i] != NONE).then_some(j * nx + i) };
        let across = |s: usize| -> (f64, f64) {
            let (m, z) = (mid(s), size(s)); let d = (flow[s].0 / z, flow[s].1 / z);
            let one = |s: usize| (flow[s].0 * d.0 + flow[s].1 * d.1).max(0.0);
            // (two places in each square crossed, a quarter in from its sides)
            let (mut wide, mut amps) = (0.0, 0.0);
            for side in [-0.5, 0.5] { let mut k = 0.5; while let Some(q) = copper((m.0 - d.1 * h * side * k, m.1 + d.0 * h * side * k)) { wide += 1.0; amps += one(q); k += 1.0 } }
            (wide * h / 2.0, amps * h / 2.0)
        };
        // (where next to nothing runs the shorter of the two ways through the square will do)
        let mut runs = vec![0u32; n];
        for (count, step, len) in [(ny, 1, nx), (nx, nx, ny)] { for r in 0..count { let start = if step == 1 { r * nx } else { r }; let mut k = 0; while k < len {
            let from = k; while k < len && x.cell[start + k * step] != NONE { k += 1 }
            for m in from..k { let s = start + m * step; runs[s] = if step == 1 { (k - from) as u32 } else { runs[s].min((k - from) as u32) } }
            if k == from { k += 1 }
        } } }
        // (width in squares, on the outline, current)
        let mut wide: Vec<(f64, f64, f64)> = (0..n).map(|s| if x.cell[s] == NONE { (0.0, 0.0, 0.0) } else if size(s) < 0.02 * top { let w = runs[s] as f64 * h; (w, w, size(s) * w) } else { let (w, a) = across(s); (w, w, a) }).collect();
        let mut near: Vec<(f64, usize)> = (0..n).filter(|s| x.cell[*s] != NONE && size(*s) >= 0.02 * top).map(|s| (rise(wide[s].2, (wide[s].0 - 1.5 * h).max(0.5 * h) * t, inner), s)).filter(|x| x.0 >= least).collect();
        near.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, s) in near.iter().take(MEASURED) {
            if self.b.clock.spent() { return out }
            let (m, z) = (mid(*s), size(*s));
            // (a middle that is copper by its row may lie on the outline)
            if let Some((a, b)) = chord(edge(), m, (-flow[*s].1 / z, flow[*s].0 / z)) { wide[*s].1 = (a + b).clamp(0.5 * h, wide[*s].0 + 2.0 * h) }
        }
        // how much of its square's width the copper has
        let full = |s: usize| if wide[s].0 > 0.0 { wide[s].1 / wide[s].0 } else { 1.0 };
        // no square gets warmer than the warmest of these would alone
        if !near.iter().any(|(_, s)| rise(wide[*s].2, wide[*s].1 * t, inner) >= least) { return out }
        // the heat: made in each square, passed on, given off
        let root: Vec<usize> = x.cell.iter().map(|c| if *c == NONE { NONE } else { self.root(*c) }).collect();
        let mut id = std::collections::HashMap::new(); let mut order = vec![];
        for r in root.iter().filter(|r| **r != NONE) { id.entry(*r).or_insert_with(|| { order.push(*r); order.len() - 1 }); }
        let (mut next, mut made, mut off) = (vec![vec![]; order.len()], vec![0.0; order.len()], vec![0.0; order.len()]);
        for (a, b, g, _) in &self.parts[x.parts.clone()] {
            let (Some(p), Some(q)) = (square(*a), square(*b)) else { continue };
            let (i, j) = (id[&root[p]], id[&root[q]]);
            if i == j { continue }
            let part = (full(p) + full(q)) / 2.0;
            next[i].push((j, g * RHO * HEAT * part)); next[j].push((i, g * RHO * HEAT * part));
            let u = done.volts[*a] - done.volts[*b];
            if u.is_finite() && (q == p + 1 || q == p + nx) { made[i] += u * u * g / 2.0 / full(p); made[j] += u * u * g / 2.0 / full(q) }
        }
        for s in (0..n).filter(|s| root[*s] != NONE) {
            let (_, w, amps) = wide[s];
            let d = rise(amps, w * t, inner).max(1.0);
            off[id[&root[s]]] += (ampacity(w * t, inner, d) / w).powi(2) * RHO / t / d * h * h * full(s);
        }
        let Some(warm) = settle(&next, &off, &made, &self.b.clock) else { return out };
        let warm: Vec<f64> = root.iter().map(|r| if *r == NONE { 0.0 } else { warm[id[r]] }).collect();
        // each hill by its top; what is nearly as warm round it belongs to it
        let mut tops: Vec<usize> = (0..n).filter(|s| warm[*s] >= least).collect();
        tops.sort_by(|a, b| warm[*b].total_cmp(&warm[*a]).then(a.cmp(b)));
        let round = |s: usize| { let (i, j) = ((s % nx) as i64, (s / nx) as i64); (-1..=1).flat_map(move |dj| (-1..=1).map(move |di| (i + di, j + dj))).filter(move |(i, j)| *i >= 0 && *j >= 0 && *i < nx as i64 && *j < ny as i64).map(move |(i, j)| j as usize * nx + i as usize) };
        let mut seen = vec![false; n];
        for s in tops {
            if seen[s] || round(s).any(|q| warm[q] > warm[s]) { continue }
            let (mut v, mut head) = (vec![s], 0); seen[s] = true;
            while head < v.len() { for q in round(v[head]) { if !seen[q] && warm[q] >= 0.7 * warm[s] { seen[q] = true; v.push(q) } } head += 1 }
            let (_, w, amps) = wide[s];
            out.push(Hot { rise: warm[s], amps, width: w, layer: x.layer, via: false, zone: true, at: point(mid(s)), section: w * t });
        }
        out
    }
}
