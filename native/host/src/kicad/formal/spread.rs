//! What a fab's tolerances do to a board: no two come out alike. An impedance is worked out again with each thing that varies at the
//! end of its range, and so is the copper of the supplies with as little of it as the fab may leave.
//!
//! What varies, and by how much, unless the fab publishes its own or the board's `.kicad_formal` says:
//!  - a track's width, 20 %: what JLCPCB publishes, and the most IPC-6012 class 2 lets a track lose;
//!  - the laminate's thickness, 10 %: what OSH Park publishes for every sheet, and JLCPCB for a whole board;
//!  - the copper's thickness, down to the least IPC-6012 accepts for its foil, and up by as much;
//!  - the permittivity, 5 %. No fab here publishes one: a guess.
use super::extract::Pcb;
use super::impedance::{self, Cut, Stack};
use super::made::Fab;
use super::Z;

fn f(v: Z) -> f64 { v as f64 / 1e6 }
/// How far things vary, as parts of one.
#[derive(Clone, Debug, PartialEq)]
pub struct Tol { /* what the rules file says, else the fab */ pub track: Option<f64>, pub laminate: f64, pub er: f64, pub control: Option<Control> }
/// What a fab holds an impedance to, as a part of it: when the order asks for that, or as its own table of tracks says.
#[derive(Clone, Debug, PartialEq)]
pub struct Control { pub fab: String, pub part: f64, pub ordered: bool }
impl Default for Tol { fn default() -> Self { Tol { track: None, laminate: 0.10, er: 0.05, control: None } } }
impl Tol {
    pub fn with(mut self, fab: Option<&Fab>, layers: usize) -> Tol {
        let Some(x) = fab else { return self };
        self.track = self.track.or_else(|| x.percent("track_tolerance", layers));
        self.control = [("impedance_tolerance", true), ("impedance_table_tolerance", false)].into_iter().find_map(|(k, ordered)| Some(Control { fab: x.id.clone(), part: x.percent(k, layers)?, ordered }));
        self
    }
    pub fn track(&self) -> f64 { self.track.unwrap_or(0.20) }
    /// In words.
    pub fn say(&self) -> String { format!("tracks ±{:.0} %, laminate ±{:.0} %, permittivity ±{:.0} %, copper as thin as IPC-6012 accepts or as much thicker", self.track() * 100.0, self.laminate * 100.0, self.er * 100.0) }
}

/// The least copper IPC-6012 class 2 accepts, µm, by foil: ½, 1 and 2 oz, outside (plated) and inside.
const OUTER: [f64; 3] = [33.4, 47.9, 78.7];
const INNER: [f64; 3] = [11.4, 24.9, 55.7];
/// The least left of copper that is `t` mm thick by the stackup.
pub fn thinnest(t: f64, inner: bool) -> f64 {
    let foil = if inner { INNER } else { OUTER }.into_iter().map(|u| u / 1e3).filter(|u| *u <= t + 1e-9).next_back().unwrap_or(0.0);
    // (heavier than the table, or none of its foils)
    foil.max(0.65 * t)
}
/// What a track may lose of its width (mm): the tolerance, but of a wide track no more than a strip along each edge, as etching eats
/// in from the edges about as far as the copper is thick.
pub fn narrower(w: f64, copper: f64, tol: f64) -> f64 { (tol * w).min((2.0 * copper).max(0.1)) }

/// How much copper a board has: by its file, or as little as the fab may leave.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Left { /* the tolerance of a track's width */ pub least: Option<f64> }
impl Left {
    pub fn copper(self, b: &Pcb, layer: usize) -> f64 { let t = f(b.copper[layer]); if self.least.is_some() { thinnest(t, layer > 0 && layer + 1 < b.layers.len()) } else { t } }
    pub fn width(self, b: &Pcb, layer: usize, w: Z) -> f64 { let w = f(w); self.least.map_or(w, |tol| w - narrower(w, f(b.copper[layer]), tol)) }
    /// The copper on a via's wall, mm: the 20 µm IPC-6012 class 2 asks for on average, or the 18 it accepts at the thinnest place.
    pub fn wall(self) -> f64 { if self.least.is_some() { 0.018 } else { 0.02 } }
}

/// What an impedance may come out at, as parts of what it is by the drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range { /* nearly every board: the parts vary each by itself, so their squares add up */ pub likely: (f64, f64), /* all of them at their end at once */ pub worst: (f64, f64), /* what matters most */ pub most: &'static str }
impl Range {
    /// The least and the most at best: with the fab holding the impedance, where it does.
    pub fn held(&self, tol: &Tol) -> (f64, f64) { let c = tol.control.as_ref().map_or(1.0, |c| c.part); (self.likely.0.max(1.0 - c), self.likely.1.min(1.0 + c)) }
}
/// The stack with its laminate and permittivity times this, and its copper thicker by this part of what it may lose.
fn stacked(s: &Stack, laminate: f64, er: f64, copper: f64) -> Stack {
    let (n, mut z) = (s.copper.len(), s.copper[0].0);
    let copper = (0..n).map(|l| {
        if l > 0 { z += (s.copper[l].0 - s.copper[l - 1].1) * laminate }
        let t = s.copper[l].1 - s.copper[l].0;
        let from = z;
        z += t + copper * (t - thinnest(t, l > 0 && l + 1 < n));
        (from, z)
    }).collect();
    Stack { copper, er: s.er.iter().map(|e| e * er).collect(), mask: s.mask }
}
/// The cut with its tracks wider (or narrower) by `by` of the most they may be: where they lie stays, so what is between them closes,
/// and so does what is between them and copper poured beside them.
fn etched(s: &Stack, c: &Cut, tol: f64, by: f64) -> Cut {
    let t = s.copper[c.layer].1 - s.copper[c.layer].0;
    let edge = |i: (f64, f64)| narrower(i.1 - i.0, t, tol) / 2.0 * by;
    let mut d = edge(c.line);
    let tracks: Vec<(f64, f64)> = [Some(c.line), c.mate].into_iter().flatten().collect();
    // (two edges never meet)
    for i in &tracks { for o in tracks.iter().chain(&c.still[c.layer]).filter(|o| *o != i) { let gap = (o.0 - i.1).max(i.0 - o.1); if gap > 0.0 { d = d.min(0.4 * gap) } } }
    let grown = |i: (f64, f64)| (i.0 - d, i.1 + d);
    let mut c = c.clone();
    c.line = grown(c.line); c.mate = c.mate.map(grown);
    let l = c.layer;
    let mut still: Vec<(f64, f64)> = vec![];
    for i in c.still[l].iter().map(|i| grown(*i)).filter(|i| i.1 > i.0) { match still.last_mut() { Some(o) if i.0 <= o.1 => o.1 = o.1.max(i.1), _ => still.push(i) } }
    c.still[l] = still;
    c
}
/// None when the impedance cannot be worked out.
pub fn range(s: &Stack, c: &Cut, tol: &Tol) -> Option<Range> {
    let own = impedance::ohms(s, c)?;
    // (each from the end that lowers the impedance to the one that raises it)
    let z = |track: f64, laminate: f64, copper: f64, er: f64| Some((impedance::ohms(&stacked(s, 1.0 + laminate * tol.laminate, 1.0 + er * tol.er, copper), &etched(s, c, tol.track(), track))? / own).ln());
    let one = [("track width", z(1.0, 0.0, 0.0, 0.0)?, z(-1.0, 0.0, 0.0, 0.0)?), ("laminate", z(0.0, -1.0, 0.0, 0.0)?, z(0.0, 1.0, 0.0, 0.0)?),
        ("copper", z(0.0, 0.0, 1.0, 0.0)?, z(0.0, 0.0, -1.0, 0.0)?), ("permittivity", z(0.0, 0.0, 0.0, 1.0)?, z(0.0, 0.0, 0.0, -1.0)?)];
    let sum = |up: f64| one.iter().map(|x| (up * x.1).max(up * x.2).max(0.0).powi(2)).sum::<f64>().sqrt();
    let most = one.iter().max_by(|a, b| (a.2 - a.1).abs().total_cmp(&(b.2 - b.1).abs()))?.0;
    Some(Range { likely: ((-sum(-1.0)).exp(), sum(1.0).exp()), worst: (z(1.0, -1.0, 1.0, 1.0)?.exp(), z(-1.0, 1.0, -1.0, -1.0)?.exp()), most })
}
