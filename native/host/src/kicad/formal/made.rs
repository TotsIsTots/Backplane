//! The board as its fab would make it. What the copper does (impedance, crosstalk, voltage and heat) rests on the board file's stackup,
//! and that is often KiCad's own, which no fab makes. The project's fab publishes the builds it makes (`fab::model::Stackup`): the file's
//! stackup is held against those of the board's layers and thickness, and where it is none of them the figures are worked out for both.
//!
//! Which build the checks take: the file's, unless it has none or the fab was chosen by a person and does not make it. The other one's
//! figures are in the `stackup` finding, when they differ enough to matter.
use super::derive::{f, note, some, stack, warn, Figure, Line, Report, Unit};
use super::extract::Pcb;
use super::impedance::{self, Stack};
use super::Z;
use crate::fab::model::{Limit, Opts, Profile, Stackup};

/// The fab a board is held against.
pub struct Fab {
    /// its profile's identifier
    pub id: String,
    /// a person chose it for the project; else it is the one Backplane orders from
    pub picked: bool,
    /// the stackup picked with it
    pub stackup: Option<String>,
    pub all: Vec<Stackup>,
    /// what it publishes of rigid boards
    limits: Vec<Limit>,
}
impl Fab {
    pub fn of(mut p: Profile, picked: bool, stackup: Option<&str>) -> Fab {
        Fab { id: p.fab, picked, stackup: stackup.map(String::from), all: p.stackups, limits: p.kinds.remove("pcb").map(|s| s.limits).unwrap_or_default() }
    }
    /// A tolerance it publishes in percent, for a board of so many layers, as a part of one.
    pub fn percent(&self, key: &str, layers: usize) -> Option<f64> {
        let o = Opts { layers: layers as f64, ..Default::default() };
        self.limits.iter().filter(|l| l.key == key && l.unit == "%" && l.when.matches(&o)).max_by_key(|l| l.when.specificity()).and_then(Limit::num).filter(|p| *p > 0.0 && *p < 50.0).map(|p| p / 100.0)
    }
}

/// Copper is the fab's when within a quarter of it (half-ounce foil is written as 15 or 18 µm, plated ounces as 35 or 43); laminate
/// within its own 10 %, a thick core within 20 %, as little depends on it; the permittivity within 10 %, 5 % of an impedance.
const COPPER: f64 = 0.25;
const THIN: f64 = 0.10;
const CORE: (f64, f64) = (0.5, 0.20);
const ER: f64 = 0.10;

/// A stackup's copper, and between each two layers of it the laminate: thickness (mm), and permittivity where the fab says it.
fn plies(s: &Stackup) -> (Vec<f64>, Vec<(f64, Option<f64>)>) {
    let (mut copper, mut gaps, mut h, mut inv) = (vec![], vec![], 0.0, Some(0.0));
    for p in &s.seq {
        if p.kind != "copper" { h += p.thickness_mm; inv = inv.zip(p.er).map(|(i, e)| i + p.thickness_mm / e); continue }
        if !copper.is_empty() { gaps.push((h, inv.filter(|i| *i > 0.0).map(|i| h / i))) }
        copper.push(p.thickness_mm);
        (h, inv) = (0.0, Some(0.0));
    }
    (copper, gaps)
}
fn off_by(a: f64, b: f64, part: f64) -> bool { (a / b).ln().abs() > (1.0 + part).ln() + 1e-9 }

/// What this one has that the board's stackup has not, in words, and how far off all of it is.
fn differs(b: &Pcb, s: &Stackup) -> (Vec<String>, f64) {
    let (copper, gaps) = plies(s);
    let (own, mut far) = (stack(b), 0.0);
    // what is alike at several places is said once
    let mut out: Vec<(String, Vec<String>, String)> = vec![];
    let mut add = |what: String, at: String, file: String| match out.iter_mut().find(|x| x.0 == what && x.2 == file) { Some(x) => x.1.push(at), None => out.push((what, vec![at], file)) };
    for (i, (h, er)) in gaps.iter().enumerate() {
        let (mine, between) = (own.copper[i + 1].0 - own.copper[i].1, format!("{} to {}", b.layers[i], b.layers[i + 1]));
        far += (mine / h).ln().abs();
        if off_by(mine, *h, if *h > CORE.0 { CORE.1 } else { THIN }) { add(format!("{h:.2} mm from"), between.clone(), format!("{mine:.2} mm")) }
        if let Some(er) = er.filter(|er| off_by(b.er[i], *er, ER)) { add(format!("εr {er:.2} from"), between, format!("{:.2}", b.er[i])) }
    }
    for (i, t) in copper.iter().enumerate() {
        let mine = f(b.copper[i]);
        if off_by(mine, *t, COPPER) { add(format!("{:.0} µm copper on", t * 1e3), b.layers[i].clone(), format!("{:.0} µm", mine * 1e3)) }
    }
    (out.into_iter().map(|(what, at, file)| format!("{what} {} (the file {file})", at.join(" and "))).collect(), far)
}
/// The board with the fab's stackup for its own. A permittivity the fab does not say stays the file's.
pub(super) fn remade(b: &Pcb, s: &Stackup) -> Pcb {
    let (copper, gaps) = plies(s);
    let mut c = b.clone();
    let nm = |mm: f64| (mm * 1e6).round() as Z;
    let mut z = 0;
    for (i, t) in copper.iter().enumerate() {
        if i > 0 { z += nm(gaps[i - 1].0); if let Some(er) = gaps[i - 1].1 { c.er[i - 1] = er } }
        z += nm(*t);
        (c.copper[i], c.depth[i]) = (nm(*t), z);
    }
    c.stacked = true;
    c
}

/// Which build the checks take, and what is to be said of it.
pub struct Made<'a> {
    fab: &'a Fab,
    /// the fab's builds of this board's layers and thickness, and the one it makes when an order does not say
    all: Vec<&'a Stackup>,
    usual: &'a Stackup,
    /// the one the file's stackup is
    own: Option<&'a Stackup>,
    why: Vec<String>,
    /// the file has none
    blank: bool,
    /// the board with the fab's usual build, unless that is the file's
    pub board: Option<Pcb>,
    /// the checks take that
    pub taken: bool,
}
impl<'a> Made<'a> {
    /// None when the fab publishes no build for such a board.
    pub fn of(b: &Pcb, fab: &'a Fab) -> Option<Made<'a>> {
        let all: Vec<&Stackup> = fab.all.iter().filter(|s| s.fits(b.layers.len() as f64, f(b.thickness)) && plies(s).0.len() == b.layers.len()).collect();
        let usual = all.iter().find(|s| Some(&s.id) == fab.stackup.as_ref()).or_else(|| all.iter().find(|s| s.default)).or(all.first()).copied()?;
        // two layers without a stackup are as thick as the board; of more, nothing is known
        let blank = !b.stacked && b.layers.len() > 2;
        let (why, _) = differs(b, usual);
        let own = if blank { None } else if why.is_empty() { Some(usual) } else {
            all.iter().map(|s| (differs(b, s), *s)).filter(|x| x.0 .0.is_empty()).min_by(|x, y| x.0 .1.total_cmp(&y.0 .1)).map(|x| x.1)
        };
        let same = own.is_some_and(|s| s.id == usual.id);
        Some(Made { fab, all, usual, own, why, blank, board: (!same).then(|| remade(b, usual)), taken: blank || own.is_none() && fab.picked })
    }
    /// The finding about the stackup. `out` is what the checks found, `other` what they find with the build that was not taken.
    pub fn say(&self, out: &mut Report, other: Option<&Report>) {
        let (id, fab) = (&self.usual.id, &self.fab.id);
        // (the finding stands by itself, so it says which fab, and why that one)
        let taken = if self.fab.picked { String::new() } else { format!(" No fab is chosen for the project, so {fab} is taken: choose another in the Fab tab.") };
        let enter = format!("Enter {id} in Board Setup, Physical Stackup: {}. Save and run DRC again.", sheets(self.usual, &crate::fab::stackup::layer_names(plies(self.usual).0.len())));
        if self.blank {
            if out.figures.is_empty() { return }
            out.findings.push(note("stackup", "info", &format!("No stackup in the board file: {id} is taken"), format!("The figures of these checks are for {id}, what {fab} makes of a board like this unless the order says otherwise.{taken}"), &enter));
            return
        }
        let Some(other) = other else { return };
        let (moved, new) = (moved(&out.figures, &other.figures), appears(out, other));
        if moved.is_empty() && new.is_empty() { return }
        let list = |v: Vec<String>| if v.len() > 6 { format!("{}; and {} more", v[..6].join("; "), v.len() - 6) } else { v.join("; ") };
        let serious = !new.is_empty() || moved.iter().any(|x| x.0 == Unit::Ohms);
        let changes = [list(moved.into_iter().map(|x| x.1).collect()), if new.is_empty() { String::new() } else { format!("and then there is: {}", list(new)) }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("; ");
        if let Some(own) = self.own {
            out.findings.push(note("stackup", "info", &format!("Order this board as {}", own.id), format!("The board file's stackup is {}. Unless the order asks for it, {fab} makes {id}, and with that: {changes}.{taken}", own.id), &format!("Choose {} when you order, with impedance control", own.id)));
            return
        }
        let mut x = warn("stackup", "Stackup is not the fab's".into(),
            format!("The board file's stackup is none that {fab} publishes. Its usual one for such a board, {id}, has {}. {}: {changes}.{taken}", self.why.join("; "), if self.taken { format!("The figures of these checks are for {id}; by the file they would be") } else { "Made so".into() }),
            vec![], format!("{enter} If the fab has agreed to the file's stackup, `auto off stackup` in the board's .kicad_formal file ends this"));
        if !serious { x.severity = "info".into() }
        out.findings.push(x);
    }
    /// The file's stackup is one the fab makes.
    pub fn is_own(&self) -> bool { self.own.is_some() }
    /// Another of the fab's builds with which every line has the impedance it wants, the tracks as they are; `lines` as worked out for
    /// the build at hand. `right` works a board out in full: the search looks at the middle of each line only.
    pub(super) fn better(&self, b: &Pcb, lines: &[Line], limit: f64, right: &dyn Fn(&Pcb) -> Option<Vec<Figure>>) -> Option<String> {
        if !lines.iter().any(|l| l.bad) { return None }
        let wanted: Vec<(&Line, f64)> = lines.iter().filter_map(|l| Some((l, l.want?))).take(8).collect();
        let mut near: Vec<(f64, &Stackup)> = self.all.iter().filter(|s| s.id != self.usual.id && self.own.is_none_or(|o| o.id != s.id)).filter_map(|s| {
            let st = pile(b, s);
            wanted.iter().try_fold(0.0f64, |worst, (l, want)| { let (cut, times) = l.middle()?; Some(worst.max((impedance::ohms(&st, cut)? * times / want - 1.0).abs())) }).filter(|w| *w <= limit / 100.0).map(|w| (w, *s))
        }).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.iter().take(2).find_map(|(_, s)| { let got = right(&remade(b, s))?; Some(format!("The fab's {} gives {} with the tracks as they are: choose it when you order, and enter it in Board Setup", s.id, some(&got.iter().filter(|x| x.want.is_some()).map(|x| x.spread.map_or_else(|| x.text(), |(lo, hi)| format!("{} (as made {lo:.0} to {hi:.0})", x.text()))).collect::<Vec<_>>(), 4))) })
    }
}
fn pile(b: &Pcb, s: &Stackup) -> Stack {
    let (copper, gaps) = plies(s);
    let mut z = 0.0;
    let copper = copper.iter().enumerate().map(|(i, t)| { if i > 0 { z += gaps[i - 1].0 } z += t; (z - t, z) }).collect();
    Stack { copper, er: gaps.iter().zip(&b.er).map(|(g, own)| g.1.unwrap_or(*own)).collect(), mask: b.mask }
}
/// A stackup as a person or an agent enters it, top to bottom.
fn sheets(s: &Stackup, layers: &[String]) -> String {
    let mut k = 0;
    s.seq.iter().map(|p| {
        if p.kind == "copper" { k += 1; return format!("{} {} mm", layers.get(k - 1).map_or("copper", String::as_str), p.thickness_mm) }
        format!("{}{} {} mm{}", p.kind, if p.material.is_empty() { String::new() } else { format!(" {}", p.material) }, p.thickness_mm, p.er.map_or(String::new(), |e| format!(" εr {e}")))
    }).collect::<Vec<_>>().join(", ")
}
/// The figures that are not nearly the same in `other`, as they are there: an impedance by 5 %, a voltage by a tenth and 5 mV. Of a
/// supply's parts the one that loses the most there.
fn moved(own: &[Figure], other: &[Figure]) -> Vec<(Unit, String)> {
    let mut far: Vec<(&Figure, &Figure)> = other.iter().filter_map(|x| {
        let o = own.iter().find(|o| o.unit == x.unit && o.name == x.name)?;
        let far = match x.unit { Unit::Ohms => off_by(x.value, o.value, 0.05), _ => (x.value - o.value).abs() > 0.005_f64.max(0.1 * o.value) };
        far.then_some((x, o))
    }).collect();
    let supply = |x: &Figure| (x.unit == Unit::Lost).then(|| x.name.split(" at ").next().unwrap_or("").to_string());
    far.sort_by(|a, b| b.0.value.total_cmp(&a.0.value));
    let mut seen = std::collections::HashSet::new();
    far.retain(|(x, _)| supply(x).is_none_or(|n| seen.insert(n)));
    far.sort_by_key(|(x, _)| x.unit != Unit::Ohms);
    far.into_iter().map(|(x, o)| (x.unit, format!("{}, not {}", x.text(), o.amount()))).collect()
}
/// What `other` warns of that `own` does not.
fn appears(own: &Report, other: &Report) -> Vec<String> {
    let at = |r: &Report| r.findings.iter().filter(|x| x.severity == "warning").map(|x| (x.rule.clone(), x.anchors.first().map(|a| a.text.clone()), x.title.clone())).collect::<Vec<_>>();
    let mine = at(own);
    at(other).into_iter().filter(|x| !mine.iter().any(|m| m.0 == x.0 && m.1 == x.1)).map(|x| x.2).collect()
}
