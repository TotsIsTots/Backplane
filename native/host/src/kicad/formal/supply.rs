//! What the currents of a supply do in its copper: the voltage each pin is left with, and how warm each track and via runs.
//!
//! A net is a network of resistors: a track piece by its length, width and copper thickness, a via's barrel between two layers, and a
//! filled zone as a grid of squares, so its necks and slots count. The feed is held at one voltage, every load draws its current, and
//! the node voltages follow (Kirchhoff's laws, by conjugate gradients). Unlike the rest of `formal` this is numerical, not exact and
//! not proved; `derive_tests` holds it against cases with a known answer.
//!
//! What it leaves out: the ground's own drop, contact and solder resistance, and how heat spreads: a track's rise is IPC-2221's for a
//! long track alone, so a short narrow piece runs cooler than said. Zones: `sheet.rs`.
use super::extract::{self, span_rect, span_via, Clock, Onto, Pcb};
use super::geom::{dist2, Pt, Rect};
use super::interval::isqrt;
use super::pcb::Fill;
use super::polygon::{edges, inside_eo};
use super::schematic::on_seg;
use super::sheet::Sheet;
use super::spread::Left;
use super::Z;
use std::collections::HashMap;

/// Copper's resistivity at 45 °C, Ω·mm: a board at work is not at 20 °C.
pub const RHO: f64 = 1.72e-5 * (1.0 + 0.00393 * 25.0);
/// Grid squares for one net's zones, and the finest square (mm).
const CELLS: f64 = 80_000.0;
const FINEST: f64 = 0.1;
/// The most squares the boxes round a net's zones may hold: a zone can be far smaller than its box, and each square takes memory.
const MOST: f64 = 4_000_000.0;

fn f(v: Z) -> f64 { v as f64 / 1e6 }
/// IPC-2221: the current (A) that warms a track of this section (mm²) by `rise` °C; inside a board, half of it.
pub fn ampacity(section: f64, inner: bool, rise: f64) -> f64 { (if inner { 0.024 } else { 0.048 }) * rise.powf(0.44) * (section * 1550.0031).powf(0.725) }
/// The same the other way round: how much a current warms it.
pub fn rise(amps: f64, section: f64, inner: bool) -> f64 { (amps / ampacity(section, inner, 1.0)).powf(1.0 / 0.44) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What { Track(usize, Pt), Via(usize), Plane }
/// A track piece, a via or a place in a zone (`sheet.rs`) under its current. `width`: the track's, the via's hole, or the zone's across the current (mm).
#[derive(Clone, Debug)]
pub struct Hot { pub rise: f64, pub amps: f64, pub width: f64, pub layer: usize, pub via: bool, pub zone: bool, pub at: Pt, pub section: f64 }
/// A solved net: volts lost at each pad (by its index in `Board.pads`), its tracks and vias from the warmest, and the part of the loss
/// that is in tracks, vias and zones.
#[derive(Clone, Debug)]
pub struct Solved { pub lost: HashMap<usize, f64>, pub hot: Vec<Hot>, pub share: [f64; 3], /* volts lost at each node, not a number where the feed does not reach */ pub volts: Vec<f64> }

/// One net's copper as resistors between nodes; nodes that touch are one (`up`).
pub struct Copper<'a> { pub b: &'a Pcb, pub left: Left, up: Vec<usize>, pub parts: Vec<(usize, usize, f64, What)>, pads: HashMap<usize, usize>, pub sheets: Vec<Sheet<'a>>, pub cell: f64 }

type Touch = (usize, Pt, Rect, f64);

impl<'a> Copper<'a> {
    fn node(&mut self) -> usize { self.up.push(self.up.len()); self.up.len() - 1 }
    pub fn root(&self, mut x: usize) -> usize { while self.up[x] != x { x = self.up[x] } x }
    fn find(&mut self, mut x: usize) -> usize { while self.up[x] != x { self.up[x] = self.up[self.up[x]]; x = self.up[x] } x }
    fn join(&mut self, a: usize, b: usize) { let (a, b) = (self.find(a), self.find(b)); if a != b { self.up[a.max(b)] = a.min(b) } }

    pub fn new(b: &'a Pcb, net: usize, left: Left) -> Copper<'a> { Copper::with(b, net, CELLS, left) }
    /// `new` with about this many squares for the net's zones.
    pub fn with(b: &'a Pcb, net: usize, cells: f64, left: Left) -> Copper<'a> {
        let bd = &b.model.board;
        let mut c = Copper { b, left, up: vec![], parts: vec![], pads: HashMap::new(), sheets: vec![], cell: 0.0 };
        let pads: Vec<_> = bd.pads.iter().filter(|p| p.net == net).collect();
        for p in &pads { let n = c.node(); c.pads.insert(p.id, n); }
        // a via is a node on every layer it passes, its barrel between them
        let vias: Vec<(usize, _)> = bd.vias.iter().enumerate().filter(|v| v.1.net == net).collect();
        let mut barrel: Vec<Vec<usize>> = vec![];
        for (i, v) in &vias {
            let ns: Vec<usize> = (v.l0..=v.l1).map(|_| c.node()).collect();
            for k in 1..ns.len() {
                let dz = f(b.depth[v.l0 + k] - b.depth[v.l0 + k - 1]).max(0.01);
                c.parts.push((ns[k - 1], ns[k], via_section(hole(b, *i), left.wall()) / (RHO * dz), What::Via(*i)));
            }
            barrel.push(ns);
        }
        let tracks: Vec<usize> = (0..b.raw_tracks.len()).filter(|i| b.raw_tracks[*i].net == net).collect();
        let mut point: HashMap<(usize, Pt), usize> = HashMap::new();
        for i in &tracks { let t = &b.raw_tracks[*i]; for e in [t.a, t.b] { if !point.contains_key(&(t.layer, e)) { let n = c.node(); point.insert((t.layer, e), n); } } }
        // copper that touches between the ends: a place on both tracks, and the way across
        let mut cuts: Vec<(usize, Pt, usize)> = vec![];
        for o in extract::overlaps(b, net) {
            let layer = b.raw_tracks[o.track].layer;
            let mut cut = |c: &mut Self, track: usize, p: Pt| { let n = *point.entry((layer, p)).or_insert_with(|| c.node()); cuts.push((track, p, n)); n };
            let i = cut(&mut c, o.track, o.at);
            match o.onto {
                Onto::Track(j, q) => { let k = cut(&mut c, j, q); let l = f(o.d);
                    if l < 1e-5 { c.join(i, k) } else { let thin = if b.raw_tracks[j].w < b.raw_tracks[o.track].w { j } else { o.track }; c.parts.push((i, k, left.width(b, layer, o.w) * left.copper(b, layer) / (RHO * l), What::Track(thin, o.at))) } }
                Onto::Via(v) => if let Some(k) = vias.iter().position(|x| x.0 == v) { let n = barrel[k][layer - vias[k].1.l0]; c.join(i, n) },
                Onto::Pad(p) => { let n = c.pads[&p]; c.join(i, n) }
            }
        }
        let mut points: Vec<((usize, Pt), usize)> = point.into_iter().collect();
        points.sort();
        for ((l, p), n) in &points {
            if b.clock.spent() { return c }
            for pd in &pads { if pd.l0 <= *l && *l <= pd.l1 && pd.r.has(*p) { c.join(*n, c.pads[&pd.id]) } }
            for ((_, v), ns) in vias.iter().zip(&barrel) { if v.l0 <= *l && *l <= v.l1 && dist2(v.c, *p) <= (v.dia / 2) * (v.dia / 2) { c.join(*n, ns[l - v.l0]) } }
        }
        for ((_, v), ns) in vias.iter().zip(&barrel) { for pd in &pads { if pd.r.has(v.c) { for l in v.l0.max(pd.l0)..=v.l1.min(pd.l1) { c.join(ns[l - v.l0], c.pads[&pd.id]) } } } }
        // a track is what lies between the pads, vias and other tracks' ends on it, the length inside a pad or a via's land being that
        // land's copper. Where it runs in a filled zone of the net it is the zone's copper: it goes in and comes out at the zone's edge
        let fills: Vec<&Fill> = bd.fills.iter().filter(|x| x.net == net && x.poly.len() > 2).collect();
        let mut doors: Vec<(usize, usize, Pt, f64)> = vec![]; // (zone, node, where, half the track's width)
        for i in &tracks {
            if b.clock.spent() { return c }
            let t = &b.raw_tracks[*i];
            let whole = f(isqrt(dist2(t.a, t.b)).unwrap_or(0));
            if whole <= 0.0 { continue }
            let (ax, ay, ux, uy) = (f(t.a.x), f(t.a.y), f(t.b.x - t.a.x) / whole, f(t.b.y - t.a.y) / whole);
            let along = |p: Pt| ((f(p.x) - ax) * ux + (f(p.y) - ay) * uy).clamp(0.0, whole);
            let at = |s: f64| Pt { x: t.a.x + (s * ux * 1e6).round() as Z, y: t.a.y + (s * uy * 1e6).round() as Z };
            // (from, to, node), in mm from the track's start
            let mut on: Vec<(f64, f64, usize)> = points.iter().filter(|((l, p), _)| *l == t.layer && on_seg(*p, t.a, t.b)).map(|((_, p), n)| (along(*p), along(*p), *n)).collect();
            on.extend(cuts.iter().filter(|x| x.0 == *i).map(|(_, p, n)| (along(*p), along(*p), *n)));
            for ((_, v), ns) in vias.iter().zip(&barrel) { if v.l0 <= t.layer && t.layer <= v.l1 { if let Some((p, q)) = span_via(t, v) { on.push((p, q, ns[t.layer - v.l0])) } } }
            for pd in &pads { if pd.l0 <= t.layer && t.layer <= pd.l1 { if let Some((p, q)) = span_rect(t, &pd.r) { on.push((p, q, c.pads[&pd.id])) } } }
            let mut within: Vec<(f64, f64)> = vec![];
            for (k, x) in fills.iter().enumerate() {
                if x.layer != t.layer { continue }
                let mut cut = vec![0.0, whole];
                for (p, q) in edges(&x.poly) {
                    let side = |r: Pt| (f(r.x) - ax) * uy - (f(r.y) - ay) * ux;
                    let (d, e) = (side(p), side(q));
                    if (d > 0.0) != (e > 0.0) { let w = d / (d - e); let s = (f(p.x) + (f(q.x - p.x)) * w - ax) * ux + (f(p.y) + (f(q.y - p.y)) * w - ay) * uy; if s > 0.0 && s < whole { cut.push(s) } }
                }
                cut.sort_by(f64::total_cmp);
                let mut runs: Vec<(f64, f64)> = vec![];
                for w in cut.windows(2) {
                    if w[1] - w[0] < 1e-5 || !inside_eo(&x.poly, at((w[0] + w[1]) / 2.0)) { continue }
                    match runs.last_mut() { Some(r) if w[0] - r.1 < 1e-4 => r.1 = w[1], _ => runs.push((w[0], w[1])) }
                }
                for (s0, s1) in runs {
                    for s in [s0, s1] { let n = c.node(); on.push((s, s, n)); doors.push((k, n, at(s), f(t.w) / 2.0)) }
                    within.push((s0, s1));
                }
            }
            on.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let section = left.width(b, t.layer, t.w) * left.copper(b, t.layer);
            let mut last = on[0];
            for o in &on[1..] {
                let l = o.0 - last.1;
                let mid = (o.0 + last.1) / 2.0;
                if l < 1e-5 { c.join(last.2, o.2) } else if !within.iter().any(|w| w.0 <= mid && mid <= w.1) { c.parts.push((last.2, o.2, section / (RHO * l), What::Track(*i, at(mid)))) }
                if o.1 >= last.1 { last = *o }
            }
        }
        // zones: one square size for the net, from their area
        let area: f64 = fills.iter().map(|x| (super::pcb::area2(&x.poly).abs() as f64) / 2e12).sum();
        let boxes: f64 = fills.iter().map(|x| { let (r, c) = (x.poly.iter().map(|p| f(p.x)), x.poly.iter().map(|p| f(p.y))); (r.clone().fold(f64::MIN, f64::max) - r.fold(f64::MAX, f64::min)) * (c.clone().fold(f64::MIN, f64::max) - c.fold(f64::MAX, f64::min)) }).sum();
        c.cell = (area / cells).sqrt().max(FINEST).max((boxes / MOST).sqrt());
        for (k, x) in fills.iter().enumerate() {
            if b.clock.spent() { return c }
            // what may touch it: (node, where, the square or pad that is one with it, the radius of the disc current spreads from alike)
            let mut touch: Vec<Touch> = vec![];
            let square = |p: Pt, r: Z| Rect::new(p.x - r, p.y - r, p.x + r, p.y + r);
            let wide = |l: usize, p: Pt| tracks.iter().map(|i| &b.raw_tracks[*i]).filter(|t| t.layer == l && (t.a == p || t.b == p)).map(|t| t.w).max().unwrap_or(0);
            for ((l, p), n) in &points { if *l == x.layer && inside_eo(&x.poly, *p) { touch.push((*n, *p, square(*p, 0), f(wide(*l, *p)) / 2.0)) } }
            for ((_, v), ns) in vias.iter().zip(&barrel) { if v.l0 <= x.layer && x.layer <= v.l1 && inside_eo(&x.poly, v.c) { touch.push((ns[x.layer - v.l0], v.c, square(v.c, v.dia * 2 / 5), f(v.dia) / 2.0)) } }
            // (a pad's thermal spokes reach into it: a corner of the fill in the pad)
            for pd in &pads { let m = Pt { x: (pd.r.x0 + pd.r.x1) / 2, y: (pd.r.y0 + pd.r.y1) / 2 }; if pd.l0 <= x.layer && x.layer <= pd.l1 && (inside_eo(&x.poly, m) || x.poly.iter().any(|q| pd.r.has(*q))) { touch.push((c.pads[&pd.id], m, pd.r, 0.295 * f(pd.r.x1 - pd.r.x0 + pd.r.y1 - pd.r.y0))) } }
            for (z, n, p, r) in &doors { if *z == k { touch.push((*n, *p, square(*p, 0), *r)) } }
            c.zone(x, &touch);
        }
        c
    }

    /// A filled zone: squares whose middle is copper, joined to their neighbours, and to what touches it.
    fn zone(&mut self, x: &'a Fill, touch: &[Touch]) {
        let (h, from) = (self.cell, self.parts.len());
        let g = self.left.copper(self.b, x.layer) / RHO; // a square of sheet, whatever its size
        let (x0, y0) = (x.poly.iter().map(|p| p.x).min().map_or(0.0, f), x.poly.iter().map(|p| p.y).min().map_or(0.0, f));
        let (x1, y1) = (x.poly.iter().map(|p| p.x).max().map_or(0.0, f), x.poly.iter().map(|p| p.y).max().map_or(0.0, f));
        let (nx, ny) = ((((x1 - x0) / h).ceil() as usize).max(1), (((y1 - y0) / h).ceil() as usize).max(1));
        const NONE: usize = usize::MAX;
        let mut cell = vec![NONE; nx * ny];
        // each row's crossings with the outline, by the even-odd rule
        let mut rows: Vec<Vec<f64>> = vec![vec![]; ny];
        for (a, b) in edges(&x.poly) {
            let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
            let (ax, ay, bx, by) = (f(a.x), f(a.y), f(b.x), f(b.y));
            let from = (((ay - y0) / h - 0.5).ceil().max(0.0)) as usize;
            for (j, row) in rows.iter_mut().enumerate().skip(from) { let y = y0 + (j as f64 + 0.5) * h; if y >= by { break } if y >= ay { row.push(ax + (bx - ax) * (y - ay) / (by - ay)) } }
        }
        for (j, row) in rows.iter_mut().enumerate() {
            row.sort_by(f64::total_cmp);
            for s in row.chunks_exact(2) {
                let from = (((s[0] - x0) / h - 0.5).ceil().max(0.0)) as usize;
                for i in from..nx { if x0 + (i as f64 + 0.5) * h >= s[1] { break } if cell[j * nx + i] == NONE { cell[j * nx + i] = self.node() } }
            }
        }
        if cell.iter().all(|c| *c == NONE) { for t in touch.windows(2) { self.join(t[0].0, t[1].0) } return } // thinner than a square everywhere
        // what is smaller than a square touches one, and current leaves it as from a disc of its own size: a square's middle stands for a
        // disc of 0.208 h, so the four ways out of it are made as good as the ring from the disc's radius to h (Peaceman's well model)
        let mut out: HashMap<usize, f64> = HashMap::new();
        let mut small = vec![false; touch.len()];
        for (k, (n, p, _, r)) in touch.iter().enumerate() {
            let (i, j) = (((f(p.x) - x0) / h) as usize, ((f(p.y) - y0) / h) as usize);
            if *r >= h || i >= nx || j >= ny || cell[j * nx + i] == NONE { continue }
            small[k] = true; self.join(*n, cell[j * nx + i]);
            let w = std::f64::consts::FRAC_PI_2 / (h / r.max(0.05 * h)).ln().max(0.1);
            let e = out.entry(j * nx + i).or_insert(w); *e = e.max(w);
        }
        for s in 0..nx * ny {
            if cell[s] == NONE { continue }
            for (ok, q) in [((s % nx) + 1 < nx, s + 1), (s / nx + 1 < ny, s + nx)] {
                if !ok || cell[q] == NONE { continue }
                let w = match (out.get(&s), out.get(&q)) { (Some(a), Some(b)) => a.max(*b), (Some(a), None) | (None, Some(a)) => *a, _ => 1.0 };
                self.parts.push((cell[s], cell[q], g * w, What::Plane));
            }
        }
        // a zone is one piece of copper: squares cut off by a neck thinner than a square are joined to the rest over the shortest gap
        let mut group = vec![NONE; nx * ny]; let mut groups: Vec<Vec<usize>> = vec![];
        for s in 0..nx * ny {
            if cell[s] == NONE || group[s] != NONE { continue }
            let k = groups.len(); group[s] = k; let mut v = vec![s]; let mut head = 0;
            while head < v.len() {
                let (i, j) = (v[head] % nx, v[head] / nx); head += 1;
                for (ok, q) in [(i > 0, v[head - 1].wrapping_sub(1)), (i + 1 < nx, v[head - 1] + 1), (j > 0, v[head - 1].wrapping_sub(nx)), (j + 1 < ny, v[head - 1] + nx)] { if ok && cell[q] != NONE && group[q] == NONE { group[q] = k; v.push(q) } }
            }
            groups.push(v);
        }
        let main = (0..groups.len()).max_by_key(|k| groups[*k].len()).unwrap_or(0);
        // the nearest square to a place (in squares) that `ok` takes
        let near = |px: f64, py: f64, ok: &dyn Fn(usize) -> bool| -> Option<(f64, usize)> {
            let (ci, cj) = (((px - x0) / h) as i64, ((py - y0) / h) as i64);
            let mut best: Option<(f64, usize)> = None;
            for r in 0..64i64 {
                if best.is_some_and(|b| b.0 < (r - 1) as f64) { break }
                for dj in -r..=r { for di in if dj.abs() == r { (-r..=r).collect::<Vec<_>>() } else { vec![-r, r] } {
                    let (i, j) = (ci + di, cj + dj);
                    if i < 0 || j < 0 || i >= nx as i64 || j >= ny as i64 { continue }
                    let q = j as usize * nx + i as usize;
                    if cell[q] == NONE || !ok(q) { continue }
                    let d = ((x0 + (i as f64 + 0.5) * h - px).powi(2) + (y0 + (j as f64 + 0.5) * h - py).powi(2)).sqrt() / h;
                    if best.is_none_or(|b| d < b.0) { best = Some((d, q)) }
                } }
            }
            best
        };
        for (k, v) in groups.iter().enumerate() {
            if k == main || self.b.clock.spent() { continue }
            let gap = v.iter().step_by(v.len() / 200 + 1).filter_map(|s| near(x0 + ((s % nx) as f64 + 0.5) * h, y0 + ((s / nx) as f64 + 0.5) * h, &|q| group[q] == main).map(|(d, q)| (d, *s, q))).min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((d, s, q)) = gap { self.parts.push((cell[s], cell[q], g / d.max(1.0), What::Plane)) }
        }
        for (n, p, r, _) in touch.iter().zip(&small).filter(|t| !t.1).map(|t| t.0) {
            // (a third of a square more on each side: m middles in a row stand for a length of m - 0.65 squares, by the same 0.208 h)
            let (i0, i1, j0, j1) = ((f(r.x0) - x0) / h - 0.325, (f(r.x1) - x0) / h + 0.325, (f(r.y0) - y0) / h - 0.325, (f(r.y1) - y0) / h + 0.325);
            let mut any = false;
            for j in (j0 - 0.5).ceil().max(0.0) as usize..ny { if j as f64 + 0.5 > j1 { break } for i in (i0 - 0.5).ceil().max(0.0) as usize..nx { if i as f64 + 0.5 > i1 { break } if cell[j * nx + i] != NONE { self.join(*n, cell[j * nx + i]); any = true } } }
            if !any { if let Some((d, q)) = near(f(p.x), f(p.y), &|_| true) { if d < 1.5 { self.join(*n, cell[q]) } else { self.parts.push((*n, cell[q], g / d, What::Plane)) } } }
        }
        self.sheets.push(Sheet { layer: x.layer, poly: &x.poly, at: (x0, y0), nx, ny, cell, parts: from..self.parts.len() });
    }

    /// The pads the copper joins to any of `feed`.
    pub fn reached(&self, feed: &[usize]) -> Vec<usize> {
        let mut up = Copper { b: self.b, left: self.left, up: self.up.clone(), parts: vec![], pads: HashMap::new(), sheets: vec![], cell: 0.0 };
        for (a, b, _, _) in &self.parts { up.join(*a, *b) }
        let on: Vec<usize> = feed.iter().filter_map(|p| self.pads.get(p)).map(|n| up.root(*n)).collect();
        let mut v: Vec<usize> = self.pads.iter().filter(|(_, n)| on.contains(&up.root(**n))).map(|(p, _)| *p).collect();
        v.sort(); v
    }

    /// The net with `feed` held at one voltage and each pad of `draws` taking its current (A). None: the numbers did not settle.
    pub fn solve(&self, feed: &[usize], draws: &[(usize, f64)]) -> Option<Solved> {
        let n = self.up.len();
        let root: Vec<usize> = (0..n).map(|i| self.root(i)).collect();
        let mut next: Vec<Vec<(usize, f64)>> = vec![vec![]; n];
        for (a, b, g, _) in &self.parts { let (a, b) = (root[*a], root[*b]); if a != b { next[a].push((b, *g)); next[b].push((a, *g)) } }
        // unknowns: what the feed reaches, but the feed itself (0 V lost)
        const OUT: usize = usize::MAX;
        let (mut id, mut order, mut seen) = (vec![OUT; n], vec![], vec![false; n]);
        let mut queue: Vec<usize> = feed.iter().filter_map(|p| self.pads.get(p)).map(|p| root[*p]).collect();
        for q in &queue { seen[*q] = true }
        let held = queue.len(); let mut head = 0;
        while head < queue.len() { let x = queue[head]; if head >= held { id[x] = order.len(); order.push(x) } head += 1; for (y, _) in &next[x] { if !seen[*y] { seen[*y] = true; queue.push(*y) } } }
        let m = order.len();
        let mut rhs = vec![0.0; m];
        for (p, amps) in draws { let x = root[*self.pads.get(p)?]; if !seen[x] { return None } if id[x] != OUT { rhs[id[x]] += amps } }
        let inside: Vec<Vec<(usize, f64)>> = order.iter().map(|x| next[*x].iter().filter(|e| id[e.0] != OUT).map(|e| (id[e.0], e.1)).collect()).collect();
        let to_feed: Vec<f64> = order.iter().map(|x| next[*x].iter().filter(|e| id[e.0] == OUT).map(|e| e.1).sum()).collect();
        let v = settle(&inside, &to_feed, &rhs, &self.b.clock)?;
        let volts = |x: usize| { let x = root[x]; if id[x] == OUT { 0.0 } else { v[id[x]] } };
        let (mut hot, mut share) = (vec![], [0.0; 3]);
        for (a, b, g, what) in &self.parts {
            if !seen[root[*a]] { continue }
            let d = (volts(*a) - volts(*b)).abs(); let amps = d * g;
            let (kind, one) = match *what {
                What::Plane => (2, None),
                What::Track(i, at) => { let t = &self.b.raw_tracks[i]; let s = self.left.width(self.b, t.layer, t.w) * self.left.copper(self.b, t.layer); let inner = t.layer > 0 && t.layer + 1 < self.b.layers.len();
                    (0, Some(Hot { rise: rise(amps, s, inner), amps, width: f(t.w), layer: t.layer, via: false, zone: false, at, section: s })) }
                // a barrel is inside the board: half of what a track in the open carries
                What::Via(i) => { let s = via_section(hole(self.b, i), self.left.wall()); (1, Some(Hot { rise: rise(amps, s, true), amps, width: f(hole(self.b, i)), layer: 0, via: true, zone: false, at: self.b.model.board.vias[i].c, section: s })) }
            };
            share[kind] += amps * d;
            hot.extend(one);
        }
        let all: f64 = share.iter().sum::<f64>().max(f64::MIN_POSITIVE);
        hot.sort_by(|a: &Hot, b: &Hot| b.rise.total_cmp(&a.rise).then(a.at.cmp(&b.at)));
        Some(Solved { lost: self.pads.iter().filter(|(_, n)| seen[root[**n]]).map(|(p, n)| (*p, volts(*n))).collect(), hot, share: share.map(|s| s / all), volts: (0..n).map(|x| if seen[root[x]] { volts(x) } else { f64::NAN }).collect() })
    }
}
/// What each node comes to when `made` flows into it, `next` joins it to others and `off` to a place held at nothing: a net's voltages,
/// a sheet's warmth. By conjugate gradients, a symmetric Gauss-Seidel sweep the preconditioner. None: the numbers did not settle.
pub fn settle(next: &[Vec<(usize, f64)>], off: &[f64], made: &[f64], clock: &Clock) -> Option<Vec<f64>> {
    let m = next.len();
    let diag: Vec<f64> = next.iter().zip(off).map(|(n, o)| n.iter().map(|e| e.1).sum::<f64>() + o).collect();
    let (mut at, mut col, mut val) = (vec![0usize], vec![], vec![]);
    for n in next { for (y, g) in n { col.push(*y); val.push(*g) } at.push(col.len()) }
    let sweep = |r: &[f64], z: &mut Vec<f64>| {
        for i in 0..m { let mut s = r[i]; for k in at[i]..at[i + 1] { if col[k] < i { s += val[k] * z[col[k]] } } z[i] = s / diag[i] }
        for i in (0..m).rev() { let mut s = 0.0; for k in at[i]..at[i + 1] { if col[k] > i { s += val[k] * z[col[k]] } } z[i] += s / diag[i] }
    };
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let (mut v, mut r, mut z, mut q) = (vec![0.0; m], made.to_vec(), vec![0.0; m], vec![0.0; m]);
    let stop = dot(made, made).sqrt() * 1e-7;
    if stop == 0.0 { return Some(v) }
    sweep(&r, &mut z); let mut p = z.clone(); let mut rz = dot(&r, &z);
    for _ in 0..6000 {
        if clock.spent() { return None }
        for i in 0..m { let mut s = diag[i] * p[i]; for k in at[i]..at[i + 1] { s -= val[k] * p[col[k]] } q[i] = s }
        let a = rz / dot(&p, &q);
        if !a.is_finite() { return None }
        for i in 0..m { v[i] += a * p[i]; r[i] -= a * q[i] }
        if dot(&r, &r).sqrt() <= stop { return Some(v) }
        sweep(&r, &mut z); let was = rz; rz = dot(&r, &z); let k = rz / was;
        for i in 0..m { p[i] = z[i] + k * p[i] }
    }
    None
}
/// A via's hole. A board may leave it out, or give next to none for a via the fab is to choose: half its pad then.
fn hole(b: &Pcb, via: usize) -> Z { let d = b.drills[via]; if d < 50_000 { b.model.board.vias[via].dia / 2 } else { d } }
/// The copper of a via's barrel across its axis (mm²).
fn via_section(drill: Z, wall: f64) -> f64 { std::f64::consts::PI * (f(drill) + wall).max(wall) * wall }
