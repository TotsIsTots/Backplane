//! The impedance of a track, or of two side by side, from the copper and the laminate round it: the electric field in a cut across the
//! tracks, on a graded grid (finite differences), once with the board's materials and once in air. The cut holds what the board has
//! there, ground poured beside the tracks, gaps in the planes and the solder mask too, which the usual formulas leave out. Numeric,
//! like `supply.rs`; held against the exact and published solutions in `impedance_tests.rs`.

/// The board's layers, top to bottom (mm, z down from the top).
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    /// each copper layer's upper and lower face
    pub copper: Vec<(f64, f64)>,
    /// the relative permittivity between each layer and the next
    pub er: Vec<f64>,
    /// the solder mask's thickness and permittivity, above and below
    pub mask: [(f64, f64); 2],
}
/// A cut across one track, or two side by side on one layer (mm along the cut).
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub layer: usize,
    pub line: (f64, f64),
    pub mate: Option<(f64, f64)>,
    /// each layer's copper that stands still (ground and supply planes), sorted and apart
    pub still: Vec<Vec<(f64, f64)>>,
    /// how far to either side, and above and below the board, the field is followed
    pub reach: f64,
}

const EPS0: f64 = 8.854_187_8e-12;
const LIGHT: f64 = 299_792_458.0;
/// The grid's finest step, at the edges of the tracks (mm), and how much each step is longer than the one before.
const FINE: f64 = 0.002;
const GROW: f64 = 1.3;
/// The step at the edge of copper that stands still, as a part of how far off it is; and beside the track, when it is what flows into
/// that copper that is asked for.
const COARSE: f64 = 0.3;
const CLOSE: f64 = 0.05;

/// The impedance in ohms: between the two tracks (differential), or of the one to the planes. None when there is nothing to work out:
/// no plane near a single track, tracks that touch.
pub fn ohms(s: &Stack, c: &Cut) -> Option<f64> { ohms_with(s, c, FINE, GROW) }
pub fn ohms_with(s: &Stack, c: &Cut, fine: f64, grow: f64) -> Option<f64> {
    if c.mate.is_none() && c.still.iter().all(|l| l.is_empty()) { return None }
    let g = Grid::new(s, c, fine, grow, COARSE)?;
    // half the voltage each way across a pair
    let swing = if c.mate.is_some() { 4.0 } else { 1.0 };
    let (with, air) = (g.energy(true)? / swing * EPS0, g.energy(false)? / swing * EPS0);
    let z = 1.0 / (LIGHT * (with * air).sqrt());
    z.is_finite().then_some(z)
}

/// The capacitance of a single track to all the copper round it, and to each of `loud` (some of `c.still`, by layer): pF per mm.
pub fn capacitance(s: &Stack, c: &Cut, loud: &[Vec<Vec<(f64, f64)>>]) -> Option<(f64, Vec<f64>)> {
    if c.mate.is_some() || c.still.iter().all(|l| l.is_empty()) { return None }
    let g = Grid::new(s, c, FINE, GROW, CLOSE)?;
    let (v, joints) = g.field(true)?;
    let unit = EPS0 * 1e9;
    let own = |p: usize, l: &[Vec<(f64, f64)>]| -> bool {
        let (x, z) = (g.x[p / g.z.len()], g.z[p % g.z.len()]);
        g.held[p] == Some(0.0) && s.copper.iter().zip(l).any(|(k, runs)| z >= k.0 - 1e-7 && z <= k.1 + 1e-7 && runs.iter().any(|i| x >= snap(&g.x, i.0) - 1e-7 && x <= snap(&g.x, i.1) + 1e-7))
    };
    let mut to = vec![];
    for l in loud {
        // what flows into that copper, over the joints that end on it
        let on: Vec<bool> = (0..g.held.len()).map(|p| own(p, l)).collect();
        to.push(joints.iter().filter(|j| on[j.0] != on[j.1]).map(|(p, _, a, b, k)| if on[*p] { k * (v[*b] - v[*a]) } else { k * (v[*a] - v[*b]) }).sum::<f64>() * unit);
    }
    Some((joints.iter().map(|(_, _, a, b, k)| k * (v[*a] - v[*b]).powi(2)).sum::<f64>() * unit, to))
}
/// The grid line nearest to an edge of copper: two edges close together may share one.
fn snap(x: &[f64], v: f64) -> f64 { let i = x.partition_point(|a| *a < v).min(x.len() - 1); if i > 0 && v - x[i - 1] < x[i] - v { x[i - 1] } else { x[i] } }
/// How far a place is from the edges of the tracks.
pub fn away(c: &Cut, x: f64) -> f64 { [Some(c.line), c.mate].into_iter().flatten().map(|(p, q)| if x < p { p - x } else if x > q { x - q } else { (x - p).min(q - x) }).fold(f64::MAX, f64::min) }

/// What joins two nodes: their numbers in `held`, in the matrix, and how well.
type Joint = (usize, usize, usize, usize, f64);
struct Grid { x: Vec<f64>, z: Vec<f64>, /* the voltage a node is held at */ held: Vec<Option<f64>>, /* permittivity of each cell */ er: Vec<f64> }
/// Steps from `a` to `b` that start at `fa` and `fb` at the ends and grow towards the middle; `b` itself is not included.
fn steps(a: f64, b: f64, fa: f64, fb: f64, grow: f64, out: &mut Vec<f64>) {
    let (mut lo, mut hi, mut da, mut db) = (a, b, fa, fb);
    let mut tail = vec![];
    out.push(a);
    while hi - lo > 1.5 * da.min(db) {
        if da <= db { lo += da; if hi - lo < 0.5 * da { break } out.push(lo); da *= grow } else { hi -= db; if hi - lo < 0.5 * db { break } tail.push(hi); db *= grow }
    }
    out.extend(tail.into_iter().rev());
}
/// Grid lines through all of `at`, each with the step wanted next to it. Of two lines nearer than a quarter of a step the finer stays.
fn lines(mut at: Vec<(f64, f64)>, grow: f64) -> Vec<f64> {
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut keep: Vec<(f64, f64)> = vec![];
    for p in at { match keep.last_mut() { Some(l) if p.0 - l.0 < 0.25 * p.1.max(l.1) => if p.1 < l.1 { *l = p }, _ => keep.push(p) } }
    let mut out = vec![];
    for w in keep.windows(2) { steps(w[0].0, w[1].0, w[0].1, w[1].1, grow, &mut out) }
    out.extend(keep.last().map(|p| p.0));
    out
}
impl Grid {
    fn new(s: &Stack, c: &Cut, fine: f64, grow: f64, side: f64) -> Option<Grid> {
        let n = s.copper.len();
        let (a, b) = match c.mate { Some(m) if m.0 > c.line.0 => (c.line, Some(m)), Some(m) => (m, Some(c.line)), None => (c.line, None) };
        if a.1 <= a.0 || b.is_some_and(|b| b.1 <= b.0 || b.0 - a.1 < 1e-6) { return None }
        let (left, right) = (a.0 - c.reach, b.unwrap_or(a).1 + c.reach);
        // nothing beyond a plane without gaps matters
        let whole = |l: usize| c.still[l].iter().any(|i| i.0 <= left && i.1 >= right);
        let (top, bottom) = ((0..c.layer).rev().find(|l| whole(*l)), (c.layer + 1..n).find(|l| whole(*l)));
        let (first, last) = (top.unwrap_or(0), bottom.unwrap_or(n - 1));
        let (z0, z1) = (top.map_or(s.copper[0].0 - c.reach, |l| s.copper[l].1), bottom.map_or(s.copper[n - 1].1 + c.reach, |l| s.copper[l].0));
        // away from the tracks a step is as long as the field there is smooth
        let own = s.copper[c.layer];
        let far_x = |x: f64| away(c, x);
        let far_z = |z: f64| if z < own.0 { own.0 - z } else if z > own.1 { z - own.1 } else { 0.0 };
        let mut zs: Vec<(f64, f64)> = vec![z0, z1, own.0, own.1].into_iter().map(|z| (z, fine.max(COARSE * far_z(z)))).collect();
        let mut xs: Vec<(f64, f64)> = [left, right, a.0, a.1].into_iter().chain(b.into_iter().flat_map(|b| [b.0, b.1])).map(|x| (x, fine.max(COARSE * far_x(x)))).collect();
        for l in first..=last {
            let d = far_z(s.copper[l].0).min(far_z(s.copper[l].1));
            for z in [s.copper[l].0, s.copper[l].1] { if z > z0 && z < z1 { zs.push((z, fine.max(COARSE * far_z(z)))) } }
            for (p, q) in &c.still[l] { for x in [*p, *q] { if x > left && x < right { xs.push((x, fine.max(if l == c.layer { side * far_x(x) } else { COARSE * far_x(x).max(d) }))) } } }
        }
        let (skin, under) = (s.mask[0].0, s.mask[1].0);
        if first == 0 && top.is_none() && skin > 0.0 { for z in [s.copper[0].0 - skin, s.copper[0].1 - skin] { zs.push((z, fine.max(COARSE * far_z(z)))) } }
        if last == n - 1 && bottom.is_none() && under > 0.0 { for z in [s.copper[n - 1].1 + under, s.copper[n - 1].0 + under] { zs.push((z, fine.max(COARSE * far_z(z)))) } }
        let (x, z) = (lines(xs, grow), lines(zs, grow));
        let e = 1e-7;
        let (nx, nz) = (x.len(), z.len());
        let on = |v: f64, i: &(f64, f64)| v >= i.0 - e && v <= i.1 + e;
        let still: Vec<Vec<(f64, f64)>> = c.still.iter().map(|l| l.iter().map(|i| (snap(&x, i.0), snap(&x, i.1))).collect()).collect();
        let mut held = vec![None; nx * nz];
        for (j, z) in z.iter().enumerate() {
            let Some(l) = (first..=last).find(|l| *z >= s.copper[*l].0 - e && *z <= s.copper[*l].1 + e) else { continue };
            for (i, x) in x.iter().enumerate() {
                held[i * nz + j] = if l == c.layer && on(*x, &a) { Some(1.0) } else if l == c.layer && b.is_some_and(|b| on(*x, &b)) { Some(-1.0) }
                    else if still[l].iter().any(|i| on(*x, i)) { Some(0.0) } else { None };
            }
        }
        let mean = |l: usize| match (l.checked_sub(1).map(|k| s.er[k]), s.er.get(l)) { (Some(a), Some(b)) => (a + b) / 2.0, (Some(a), None) => a, (None, Some(b)) => *b, _ => 1.0 };
        // the mask lies on the laminate, on the copper and down its sides
        let coat = |x: f64, z: f64, l: usize, (t, er): (f64, f64), up: bool| -> f64 {
            let (p, q) = s.copper[l];
            let near = |i: &(f64, f64)| x > i.0 - t && x < i.1 + t;
            let over = (l == c.layer && (near(&a) || b.is_some_and(|b| near(&b)))) || c.still[l].iter().any(near);
            let deep = if up { if over { z > p - t } else { z > q - t } } else if over { z < q + t } else { z < p + t };
            if deep { er } else { 1.0 }
        };
        let material = |x: f64, z: f64| -> f64 {
            if z < s.copper[0].1 { return if n == 1 || first == 0 { coat(x, z, 0, s.mask[0], true) } else { 1.0 } }
            if z > s.copper[n - 1].0 { return coat(x, z, n - 1, s.mask[1], false) }
            for l in 0..n { if z <= s.copper[l].1 { return if z >= s.copper[l].0 { mean(l) } else { s.er[l - 1] } } }
            1.0
        };
        let mut er = Vec::with_capacity((nx - 1) * (nz - 1));
        for i in 0..nx - 1 { for j in 0..nz - 1 { er.push(material((x[i] + x[i + 1]) / 2.0, (z[j] + z[j + 1]) / 2.0)) } }
        Some(Grid { x, z, held, er })
    }
    /// Twice the field's energy a unit of length, in units of the vacuum's permittivity: the capacitance for one volt.
    fn energy(&self, laminate: bool) -> Option<f64> { self.field(laminate).map(|(v, joints)| joints.iter().map(|(_, _, a, b, g)| g * (v[*a] - v[*b]).powi(2)).sum()) }
    /// The voltage at every node, and the joints between them.
    fn field(&self, laminate: bool) -> Option<(Vec<f64>, Vec<Joint>)> {
        let (nx, nz) = (self.x.len(), self.z.len());
        let cell = |i: usize, j: usize| if laminate { self.er[i * (nz - 1) + j] } else { 1.0 };
        let (dx, dz) = (|i: usize| self.x[i + 1] - self.x[i], |j: usize| self.z[j + 1] - self.z[j]);
        // what joins a node to the next one across and the next one down
        let across = |i: usize, j: usize| ((if j > 0 { cell(i, j - 1) * dz(j - 1) } else { 0.0 }) + if j + 1 < nz { cell(i, j) * dz(j) } else { 0.0 }) / 2.0 / dx(i);
        let down = |i: usize, j: usize| ((if i > 0 { cell(i - 1, j) * dx(i - 1) } else { 0.0 }) + if i + 1 < nx { cell(i, j) * dx(i) } else { 0.0 }) / 2.0 / dz(j);
        // the short side of the grid is the width of the band
        let flip = nx < nz;
        let (n, w) = (nx * nz, nx.min(nz));
        let at = |i: usize, j: usize| if flip { j * nx + i } else { i * nz + j };
        let mut m = Band { w, a: vec![0.0; n * (w + 1)] };
        let mut v = vec![0.0; n];
        let mut joints: Vec<Joint> = Vec::with_capacity(2 * n);
        for i in 0..nx { for j in 0..nz {
            if i + 1 < nx { joints.push((i * nz + j, (i + 1) * nz + j, at(i, j), at(i + 1, j), across(i, j))) }
            if j + 1 < nz { joints.push((i * nz + j, i * nz + j + 1, at(i, j), at(i, j + 1), down(i, j))) }
            if let Some(u) = self.held[i * nz + j] { m.a[at(i, j) * (w + 1) + w] = 1.0; v[at(i, j)] = u }
        } }
        for (p, q, a, b, g) in &joints {
            match (self.held[*p], self.held[*q]) {
                (None, None) => { m.a[a * (w + 1) + w] += g; m.a[b * (w + 1) + w] += g; m.a[b * (w + 1) + w - (b - a)] -= g }
                (None, Some(u)) => { m.a[a * (w + 1) + w] += g; v[*a] += g * u }
                (Some(u), None) => { m.a[b * (w + 1) + w] += g; v[*b] += g * u }
                _ => {}
            }
        }
        m.solve(&mut v)?;
        Some((v, joints))
    }
}

/// A symmetric matrix of which each row holds its diagonal (last) and the `w` numbers before it.
struct Band { w: usize, a: Vec<f64> }
impl Band {
    /// Cholesky's way, in place. None when the matrix is not positive.
    fn solve(&mut self, v: &mut [f64]) -> Option<()> {
        let (w, s) = (self.w, self.w + 1);
        // (four sums side by side: the compiler may not reorder a single one)
        fn dot(a: &[f64], b: &[f64]) -> f64 {
            let mut t = [0.0; 4];
            let (ca, cb) = (a.chunks_exact(4), b.chunks_exact(4));
            let rest: f64 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
            for (x, y) in ca.zip(cb) { for k in 0..4 { t[k] += x[k] * y[k] } }
            t.iter().sum::<f64>() + rest
        }
        for i in 0..v.len() {
            let (done, row) = self.a.split_at_mut(i * s);
            let row = &mut row[..s];
            for j in i.saturating_sub(w)..i {
                // row i holds column c at c + w - i, row j at c + w - j; both start at column i - w
                let (at, k) = (j + w - i, i.saturating_sub(w));
                let (p, q) = (k + w - i, k + w - j);
                let above = &done[j * s..(j + 1) * s];
                row[at] = (row[at] - dot(&row[p..at], &above[q..w])) / above[w];
            }
            let d = row[w] - dot(&row[..w], &row[..w]);
            if d <= 0.0 || !d.is_finite() { return None }
            row[w] = d.sqrt();
            let k = i.min(w);
            v[i] = (v[i] - dot(&row[w - k..w], &v[i - k..i])) / row[w];
        }
        for i in (0..v.len()).rev() {
            let k = i.min(w);
            let row = &self.a[i * s..(i + 1) * s];
            v[i] /= row[w];
            let u = v[i];
            for (x, l) in v[i - k..i].iter_mut().zip(&row[w - k..w]) { *x -= l * u }
        }
        Some(())
    }
}
