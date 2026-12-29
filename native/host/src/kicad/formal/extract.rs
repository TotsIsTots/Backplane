//! A real KiCad board or schematic as the IR the proved checkers read (`ir::Model`), and a board's rules file as its specs.
//! Reading is by the hub's own S-expression parser (`kicad::sexpr`) and schematic geometry (`kicad::sch_audit`). Coordinates are
//! read as exact decimal millimetres into integer nanometres: no float is involved for anything at a right angle.
//!
//! This layer is not verified: the theorems are about the IR. What it assumes of KiCad is written at each step.
use super::geom::{dist2, pt, Pt, Rect};
use super::interval::{isqrt, I};
use super::ir::{Model, Spec};
use super::pcb::{Box3, Fill, LoopSpec, Moat, Pad, ReturnSpec, StitchSpec, Track, Via};
use super::polygon::{inside_eo, seg_avoids_rect};
use super::power::{trace_ampacity, via_ampacity, DecapSpec, PdnSpec};
use super::schematic::{on_seg, PowerSym, SLabel, SPin, Sheet, Wire};
use super::signal::{ImpSpec, SkewSpec};
use super::creepage::{Creep3Spec, CreepSpec};
use super::engineering::{DividerSpec, StackSpec, ThermalSpec};
use super::Z;
use super::super::sexpr::{self, Sx};
use std::collections::HashMap;

/// Exact decimal millimetres to nanometres ("12.5" → 12_500_000). More than six decimals are cut (KiCad writes at most six).
pub fn nm(s: &str) -> Option<Z> {
    let (neg, s) = match s.strip_prefix('-') { Some(r) => (true, r), None => (false, s.strip_prefix('+').unwrap_or(s)) };
    let (i, f) = s.split_once('.').unwrap_or((s, ""));
    if i.is_empty() && f.is_empty() || !i.bytes().all(|b| b.is_ascii_digit()) || !f.bytes().all(|b| b.is_ascii_digit()) { return None }
    // (a number no board has is as large as one may be, not an overflow)
    let i = i.trim_start_matches('0');
    if i.len() > 15 { return Some(if neg { -HUGE } else { HUGE }) }
    let mut v: Z = if i.is_empty() { 0 } else { i.parse().ok()? };
    v *= 1_000_000;
    let mut scale = 100_000;
    for d in f.bytes().take(6) { v += (d - b'0') as Z * scale; scale /= 10 }
    Some(if neg { -v } else { v })
}
const HUGE: Z = 1_000_000_000_000_000_000_000;
/// How far from the page's corner a board file's places may be, nm: 1.8 m. `cross` is no more than the area of the square all lies in, and
/// its square must fit a `Z`. KiCad itself keeps to 2.1 m.
pub const FAR: Z = 1_800_000_000;
fn near(v: Z) -> Z { v.clamp(-FAR, FAR) }
fn nmf(x: &Sx, i: usize) -> Z { near(nm(x.arg(i)).unwrap_or(0)) }
/// A size: none is less than nothing, nor larger than a metre.
fn size(x: &Sx, i: usize) -> Z { nmf(x, i).clamp(0, 1_000_000_000) }
fn xy(x: &Sx) -> Pt { pt(nmf(x, 0), nmf(x, 1)) }
/// A rectangle's corners, in the range.
fn boxed(x0: Z, y0: Z, x1: Z, y1: Z) -> Rect { Rect::new(near(x0), near(y0), near(x1), near(y1)) }
/// Millimetres as text, for messages.
pub fn mm(v: Z) -> String { let s = if v < 0 { "-" } else { "" }; let a = v.abs(); format!("{}{}.{:03}", s, a / 1_000_000, a % 1_000_000 / 1000) }

/// A footprint pad as the rules name it ("U3.4"), with its index in `Board.pads`, its footprint's in `Pcb.refs` and the schematic
/// pin's type as KiCad wrote it on the pad ("power_in"; "" on a board that did not come from a schematic).
#[derive(Clone, Debug)]
pub struct PadRef { pub name: String, pub pad: usize, pub centre: Pt, pub part: usize, pub kind: String, /* what the pin is called in its symbol: "FB", "P1.04/AIN0" */ pub what: String }

/// A board read from a .kicad_pcb.
#[derive(Clone, Debug, Default)]
pub struct Pcb {
    pub model: Model,
    /// copper layer names, top to bottom: a layer's IR index is its position here
    pub layers: Vec<String>,
    /// net names: a net's IR id is its position here (0 is "no net")
    pub nets: Vec<String>,
    pub pads: Vec<PadRef>,
    /// footprint references, by `Box3.id` and by the pad ids' footprint
    pub refs: Vec<String>,
    /// each footprint's library name ("Connector_USB:USB_A"), as `refs`
    pub libs: Vec<String>,
    /// tracks as drawn (the IR's diagonal tracks are cut into collinear pieces, see `split`)
    pub raw_tracks: Vec<Track>,
    /// track drill of each via, by position in `Board.vias`
    pub drills: Vec<Z>,
    /// Edge.Cuts rectangles: the outline and milled slots drawn as rectangles or as four lines
    pub edge_rects: Vec<Rect>,
    /// everything drawn on Edge.Cuts, the footprints' too, as straight pieces: the outline, slots and cut-outs
    pub edges: Vec<(Pt, Pt)>,
    pub thickness: Z,
    /// each copper layer's thickness and how deep it lies, from the board's stackup (1 oz, evenly spaced, without one)
    pub copper: Vec<Z>,
    pub depth: Vec<Z>,
    /// the relative permittivity of the laminate between each copper layer and the next (4.5 where the stackup says none)
    pub er: Vec<f64>,
    /// the solder mask above and below: thickness (mm) and permittivity
    pub mask: [(f64, f64); 2],
    /// the board file has a stackup with every copper layer
    pub stacked: bool,
    /// zones of a net that hold no filled copper in the file: "GND on In1.Cu"
    pub unfilled: Vec<String>,
    /// places farther out than `FAR`, read as if they were there
    pub odd: usize,
    /// how long may be worked on this board
    pub clock: Clock,
    /// `nets` the other way round
    ids: HashMap<String, usize>,
    /// what a track, via, pad or fill id points at, for messages: (kind, text)
    pub what: HashMap<(usize, usize), String>,
}

/// How long the checks of a board may take, and whether they are to end. Whoever loops over a board's copper looks at `spent` and
/// leaves early; what was found by then is of part of the board, so `derive` throws that check's findings away and says so.
#[derive(Clone, Debug, Default)]
pub struct Clock { until: Option<std::time::Instant>, over: std::sync::Arc<std::sync::atomic::AtomicBool> }
impl Clock {
    pub fn of(time: std::time::Duration) -> Clock { Clock { until: std::time::Instant::now().checked_add(time), ..Default::default() } }
    pub fn end(&self) { self.over.store(true, std::sync::atomic::Ordering::Relaxed) }
    pub fn spent(&self) -> bool {
        if self.over.load(std::sync::atomic::Ordering::Relaxed) { return true }
        let past = self.until.is_some_and(|t| std::time::Instant::now() >= t);
        if past { self.end() }
        past
    }
}

impl Pcb {
    pub fn layer(&self, name: &str) -> Option<usize> { self.layers.iter().position(|l| l == name) }
    pub fn net(&self, name: &str) -> Option<usize> { self.ids.get(name).copied() }
    pub fn pad(&self, name: &str) -> Option<&PadRef> { self.pads.iter().find(|p| p.name == name) }
    fn net_id(&mut self, name: &str) -> usize {
        if let Some(i) = self.net(name) { return i }
        self.nets.push(name.to_string());
        self.ids.insert(name.to_string(), self.nets.len() - 1);
        self.nets.len() - 1
    }
}

/// The net an item names: KiCad 10 writes `(net "NAME")`, earlier formats `(net N "NAME")` or `(net N)` with a table up top.
fn net_name(x: &Sx, table: &HashMap<String, String>) -> String { clean(&listed(x, table)) }
/// A name goes into messages for people and agents: it stays on its line.
fn clean(s: &str) -> String { s.replace(|c: char| c.is_control(), " ") }
fn listed(x: &Sx, table: &HashMap<String, String>) -> String {
    let n = x.get("net");
    if !n.arg(1).is_empty() { return n.arg(1).to_string() }
    let a = n.arg(0);
    if matches!(n.args().first(), Some(Sx::Atom(_))) { if let Some(t) = table.get(a) { return t.clone() } }
    a.to_string()
}

/// A placement: `at` and a rotation in degrees. A local point is turned as KiCad turns it (y down, positive angles counter-clockwise).
#[derive(Clone, Copy)]
struct Place { at: Pt, deg: i64, rad: f64 }
impl Place {
    fn of(x: &Sx) -> Place {
        // KiCad 10 writes a footprint's origin and angle as a transform; its presence is authoritative (as `board::fp_place`)
        let tr = x.get("transform");
        let (a, d): (&Sx, f64) = if tr.name().is_empty() { let a = x.get("at"); (a, a.arg(2).parse().unwrap_or(0.0)) } else { (tr.get("translate"), tr.attr("rotate").parse().unwrap_or(0.0)) };
        Place { at: xy(a), deg: if d.fract() == 0.0 { (d as i64).rem_euclid(360) } else { -1 }, rad: d.to_radians() }
    }
    fn put(&self, p: Pt) -> Pt {
        let (x, y) = match self.deg {
            0 => (p.x, p.y), 90 => (p.y, -p.x), 180 => (-p.x, -p.y), 270 => (-p.y, p.x),
            _ => { let (s, c) = self.rad.sin_cos(); let (fx, fy) = (p.x as f64, p.y as f64); ((fx * c + fy * s).round() as Z, (fy * c - fx * s).round() as Z) }
        };
        pt(near(self.at.x + x), near(self.at.y + y))
    }
}

/// Cut a diagonal track into collinear pieces at lattice points of its own centre line, each about two widths long. The copper is
/// the same set of points (a capsule is the union of the capsules of its pieces); the pieces' bounding boxes hug the track, which
/// is what the return-path check covers with plane copper.
pub fn split(t: &Track) -> Vec<Track> {
    let (dx, dy) = (t.b.x - t.a.x, t.b.y - t.a.y);
    if dx == 0 || dy == 0 { return vec![t.clone()] }
    let g = gcd(dx.abs(), dy.abs());
    let len = isqrt(dx * dx + dy * dy).unwrap_or(0);
    let k = (len / (2 * t.w.max(1)).max(1)).clamp(1, 64).min(g);
    let (ux, uy) = (dx / g, dy / g);
    (0..k).map(|i| { let (j0, j1) = (i * g / k, (i + 1) * g / k); Track { a: pt(t.a.x + j0 * ux, t.a.y + j0 * uy), b: pt(t.a.x + j1 * ux, t.a.y + j1 * uy), ..t.clone() } }).collect()
}
fn gcd(a: Z, b: Z) -> Z { if b == 0 { a } else { gcd(b, a % b) } }

/// Read a .kicad_pcb. `None` when the file is not a finished board.
pub fn pcb(bytes: &[u8]) -> Option<Pcb> {
    let whole = sexpr::mended(bytes);
    let forms = sexpr::forms(&whole)?;
    let mut b = Pcb { nets: vec![String::new()], ids: HashMap::from([(String::new(), 0)]), thickness: 1_600_000, ..Default::default() };
    let mut table: HashMap<String, String> = HashMap::new();
    let mut edge_lines: Vec<(Pt, Pt)> = vec![];
    let mut stackup: Vec<Ply> = vec![];
    let (mut tid, mut vid, mut fid) = (0usize, 0usize, 0usize);
    for f in &forms {
        let x = sexpr::parse(f);
        match x.name() {
            "general" => if nm(x.attr("thickness")).is_some_and(|t| t > 0) { b.thickness = size(x.get("thickness"), 0) },
            "layers" => {
                // (0 "F.Cu" signal) ...: the copper layers, front first, back last, inner layers by their number in between
                let mut cu: Vec<(i64, String)> = x.args().iter().filter(|l| l.arg(0).ends_with(".Cu")).map(|l| {
                    let name = l.arg(0).to_string();
                    let ord = match name.as_str() { "F.Cu" => 0, "B.Cu" => i64::MAX, n => n.trim_start_matches("In").trim_end_matches(".Cu").parse().unwrap_or(1) };
                    (ord, name)
                }).collect();
                cu.sort();
                b.layers = cu.into_iter().map(|l| l.1).collect();
            }
            // the plies, top to bottom, each with its thickness (a dielectric may be of several sheets)
            "setup" => stackup = x.get("stackup").all("layer").map(|l| {
                let ers: Vec<f64> = l.all("epsilon_r").filter_map(|e| e.arg(0).parse().ok()).filter(|e: &f64| (1.0..=100.0).contains(e)).collect();
                Ply { name: l.arg(0).to_string(), sheets: l.all("thickness").enumerate().map(|(i, t)| (size(t, 0), ers.get(i).or(ers.last()).copied())).collect() }
            }).collect(),
            "net" => { table.insert(x.arg(0).to_string(), x.arg(1).to_string()); }
            "segment" | "arc" => {
                let net = b.net_id(&net_name(&x, &table));
                let Some(layer) = b.layer(x.attr("layer")) else { continue };
                let w = size(x.get("width"), 0);
                // an arc track is read as its two chords (start-mid, mid-end)
                let ps: Vec<Pt> = if x.name() == "arc" { vec![xy(x.get("start")), xy(x.get("mid")), xy(x.get("end"))] } else { vec![xy(x.get("start")), xy(x.get("end"))] };
                for s in ps.windows(2) {
                    let t = Track { id: tid, net, layer, a: s[0], b: s[1], w };
                    b.what.insert((0, tid), format!("track [{}] on {} from ({}, {}) to ({}, {})", b.nets[net], b.layers[layer], mm(t.a.x), mm(t.a.y), mm(t.b.x), mm(t.b.y)));
                    b.model.board.tracks.extend(split(&t));
                    b.raw_tracks.push(t);
                    tid += 1;
                }
            }
            "via" => {
                let net = b.net_id(&net_name(&x, &table));
                let ls: Vec<usize> = x.get("layers").args().iter().filter_map(|l| b.layer(l.text())).collect();
                let (Some(l0), Some(l1)) = (ls.iter().min(), ls.iter().max()) else { continue };
                let c = xy(x.get("at"));
                b.what.insert((1, vid), format!("via [{}] at ({}, {})", b.nets[net], mm(c.x), mm(c.y)));
                b.model.board.vias.push(Via { id: vid, net, c, dia: size(x.get("size"), 0), l0: *l0, l1: *l1 });
                b.drills.push(size(x.get("drill"), 0));
                vid += 1;
            }
            "zone" => {
                let net = b.net_id(&net_name(&x, &table));
                // (before KiCad 6 a zone is on one layer, and its fills do not say it again)
                let on: Vec<&str> = if x.attr("layer").is_empty() { x.get("layers").args().iter().map(|l| l.text()).collect() } else { vec![x.attr("layer")] };
                if net != 0 && x.all("filled_polygon").next().is_none() && on.iter().any(|l| l.ends_with(".Cu")) { b.unfilled.push(format!("{} on {}", b.nets[net], on.join(", "))) }
                for fp in x.all("filled_polygon") {
                    let Some(layer) = b.layer(if fp.attr("layer").is_empty() { x.attr("layer") } else { fp.attr("layer") }) else { continue };
                    let poly: Vec<Pt> = fp.get("pts").all("xy").map(xy).collect();
                    b.what.insert((3, fid), format!("zone fill [{}] on {}", b.nets[net], b.layers[layer]));
                    b.model.board.fills.push(Fill { id: fid, net, layer, poly });
                    fid += 1;
                }
            }
            "footprint" | "module" => footprint(&mut b, &x, &table),
            "gr_rect" if x.attr("layer") == "Edge.Cuts" => { let (s, e) = (xy(x.get("start")), xy(x.get("end"))); b.edge_rects.push(Rect::new(s.x.min(e.x), s.y.min(e.y), s.x.max(e.x), s.y.max(e.y))) }
            "gr_line" if x.attr("layer") == "Edge.Cuts" => edge_lines.push((xy(x.get("start")), xy(x.get("end")))),
            _ => {}
        }
        if x.attr("layer") == "Edge.Cuts" { b.edges.extend(outline(&x)) }
    }
    b.edge_rects.extend(rects_of_lines(&edge_lines));
    if b.layers.is_empty() { return None }
    let out = |p: &Pt| p.x.abs() >= FAR || p.y.abs() >= FAR;
    let bd = &b.model.board;
    b.odd = b.raw_tracks.iter().filter(|t| out(&t.a) || out(&t.b)).count() + bd.vias.iter().filter(|v| out(&v.c)).count() + b.pads.iter().filter(|p| out(&p.centre)).count()
        + bd.fills.iter().filter(|f| f.poly.iter().any(out)).count() + b.edges.iter().filter(|e| out(&e.0) || out(&e.1)).count();
    let n = b.layers.len();
    b.copper = vec![OUNCE; n];
    b.depth = (0..n).map(|i| b.thickness * i as Z / (n as Z - 1).max(1)).collect();
    let mut z = 0;
    let plies: Vec<(usize, Z, Z)> = stackup.iter().filter_map(|p| { let t = p.sheets.iter().map(|s| s.0).sum::<Z>(); z += t; b.layer(&p.name).map(|l| (l, t, z)) }).collect();
    // (a stackup that does not have every copper layer is of another board)
    b.stacked = plies.len() == n && (0..n).all(|l| plies.iter().any(|p| p.0 == l));
    if b.stacked { for (l, t, z) in plies { if t > 0 { b.copper[l] = t } b.depth[l] = z } }
    b.er = vec![LAMINATE; n - 1];
    b.mask = [MASK; 2];
    if b.stacked {
        // the sheets between two copper layers are capacitors in series
        let (mut l, mut h, mut inv) = (0usize, 0.0, 0.0);
        for p in &stackup {
            if let Some(k) = b.layer(&p.name) { if k > 0 && k <= n - 1 && h > 0.0 { b.er[k - 1] = h / inv } (l, h, inv) = (k + 1, 0.0, 0.0); continue }
            let side = usize::from(l == n);
            for (t, er) in &p.sheets { let t = *t as f64 / 1e6; if p.name.ends_with(".Mask") { b.mask[side] = (t, er.unwrap_or(MASK.1)) } else if t > 0.0 { h += t; inv += t / er.unwrap_or(LAMINATE) } }
        }
    }
    Some(b)
}

/// One layer of a stackup: its name, and its sheets' thickness and permittivity.
struct Ply { name: String, sheets: Vec<(Z, Option<f64>)> }
/// FR-4's permittivity and a solder mask's (mm, permittivity), as KiCad takes them.
const LAMINATE: f64 = 4.5;
const MASK: (f64, f64) = (0.01, 3.3);
/// 1 oz copper.
const OUNCE: Z = 35_000;

/// A drawn shape as straight pieces, round ones to a few hundredths of a millimetre at a board's size.
fn outline(g: &Sx) -> Vec<(Pt, Pt)> {
    const TURN: f64 = std::f64::consts::TAU;
    let at = |n: &str| xy(g.get(n));
    // round `c` from the angle of `s`, by `by`
    let round = |c: (f64, f64), s: Pt, by: f64| -> Vec<Pt> {
        let (dx, dy) = (s.x as f64 - c.0, s.y as f64 - c.1);
        let n = (by.abs() / TURN * 64.0).ceil().max(1.0) as usize;
        (0..=n).map(|k| { let (sin, cos) = (by * k as f64 / n as f64).sin_cos(); pt((c.0 + dx * cos - dy * sin).round() as Z, (c.1 + dx * sin + dy * cos).round() as Z) }).collect()
    };
    let ps: Vec<Pt> = match g.name().get(3..) {
        Some("line") => vec![at("start"), at("end")],
        Some("rect") => { let (s, e) = (at("start"), at("end")); vec![s, pt(e.x, s.y), e, pt(s.x, e.y), s] }
        Some("circle") => { let c = at("center"); round((c.x as f64, c.y as f64), at("end"), TURN) }
        Some("poly") => { let mut v: Vec<Pt> = g.get("pts").all("xy").map(xy).collect(); v.extend(v.first().copied()); v }
        Some("curve") => {
            let c: Vec<Pt> = g.get("pts").all("xy").map(xy).collect();
            let [a, b, d, e] = c[..] else { return vec![] };
            (0..=32).map(|k| { let t = k as f64 / 32.0; let u = 1.0 - t; let of = |a: Z, b: Z, d: Z, e: Z| (u * u * u * a as f64 + 3.0 * u * u * t * b as f64 + 3.0 * u * t * t * d as f64 + t * t * t * e as f64).round() as Z; pt(of(a.x, b.x, d.x, e.x), of(a.y, b.y, d.y, e.y)) }).collect()
        }
        // (before KiCad 6: the centre, where it starts and how far it goes round)
        Some("arc") if g.get("mid").name().is_empty() => { let c = at("start"); round((c.x as f64, c.y as f64), at("end"), g.attr("angle").parse::<f64>().ok().filter(|a| a.abs() <= 360.0).unwrap_or(0.0).to_radians()) }
        Some("arc") => {
            let (s, m, e) = (at("start"), at("mid"), at("end"));
            // the circle through the three; three in a line are a line
            let (bx, by, cx, cy) = ((m.x - s.x) as f64, (m.y - s.y) as f64, (e.x - s.x) as f64, (e.y - s.y) as f64);
            let d = 2.0 * (bx * cy - by * cx);
            if d.abs() < 1.0 { vec![s, e] } else {
                let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
                let c = (s.x as f64 + (cy * b2 - by * c2) / d, s.y as f64 + (bx * c2 - cx * b2) / d);
                let angle = |p: Pt| (p.y as f64 - c.1).atan2(p.x as f64 - c.0);
                let (to, mid) = ((angle(e) - angle(s)).rem_euclid(TURN), (angle(m) - angle(s)).rem_euclid(TURN));
                round(c, s, if mid <= to { to } else { to - TURN })
            }
        }
        _ => vec![],
    };
    ps.windows(2).map(|w| (w[0], w[1])).collect()
}
/// Rectangles drawn as four axis-aligned Edge.Cuts lines (a milled slot is usually drawn so).
fn rects_of_lines(ls: &[(Pt, Pt)]) -> Vec<Rect> {
    let has = |a: Pt, b: Pt| ls.iter().any(|l| (l.0 == a && l.1 == b) || (l.0 == b && l.1 == a));
    let mut out: Vec<Rect> = vec![];
    for l in ls {
        if l.0.y != l.1.y || l.0.x == l.1.x { continue }
        let (x0, x1, y0) = (l.0.x.min(l.1.x), l.0.x.max(l.1.x), l.0.y);
        for m in ls {
            if m.0.y != m.1.y || m.0.y <= y0 || m.0.x.min(m.1.x) != x0 || m.0.x.max(m.1.x) != x1 { continue }
            let y1 = m.0.y;
            if has(pt(x0, y0), pt(x0, y1)) && has(pt(x1, y0), pt(x1, y1)) { let r = Rect::new(x0, y0, x1, y1); if !out.contains(&r) { out.push(r) } }
        }
    }
    out
}

fn footprint(b: &mut Pcb, x: &Sx, table: &HashMap<String, String>) {
    let pl = Place::of(x);
    let refd = x.args().iter().find(|c| c.name() == "property" && c.arg(0) == "Reference").map(|c| c.arg(1).to_string())
        .or_else(|| x.args().iter().find(|c| c.name() == "fp_text" && c.arg(0) == "reference").map(|c| c.arg(1).to_string())).map(|r| clean(&r)).unwrap_or_default();
    let fp_index = b.refs.len();
    b.refs.push(refd.clone());
    b.libs.push(x.arg(0).to_string());
    for g in x.args().iter().filter(|g| g.name().starts_with("fp_") && g.attr("layer") == "Edge.Cuts") { b.edges.extend(outline(g).into_iter().map(|(p, q)| (pl.put(p), pl.put(q)))) }
    let back = x.attr("layer") == "B.Cu";
    let last = b.layers.len() - 1;
    for p in x.all("pad") {
        let ls: Vec<&str> = p.get("layers").args().iter().map(|l| l.text()).collect();
        let span = if ls.iter().any(|l| matches!(*l, "*.Cu" | "F&B.Cu")) { Some((0, last)) } else {
            let v: Vec<usize> = ls.iter().filter_map(|l| b.layer(l)).collect();
            v.iter().min().map(|lo| (*lo, *v.iter().max().unwrap()))
        };
        let Some((l0, l1)) = span else { continue }; // no copper: a mounting hole, a paste-only aperture
        let net = b.net_id(&net_name(p, table));
        let c = pl.put(xy(p.get("at")));
        let (w, h) = (size(p.get("size"), 0), size(p.get("size"), 1));
        // the pad's own angle is written absolute; its box is exact at right angles, the circumscribed square otherwise
        let pd: f64 = p.get("at").arg(2).parse().unwrap_or(0.0);
        let (hx, hy) = if pd.fract() == 0.0 && (pd as i64).rem_euclid(180) == 0 { ((w + 1) / 2, (h + 1) / 2) }
            else if pd.fract() == 0.0 && (pd as i64).rem_euclid(180) == 90 { ((h + 1) / 2, (w + 1) / 2) }
            else { let d = isqrt(w * w + h * h).unwrap_or(0) / 2 + 1; (d, d) };
        // the copper lies beside its hole when the pad says so, and one of its own shape goes as far as its pieces
        let at = Place { at: c, deg: if pd.fract() == 0.0 { (pd as i64).rem_euclid(360) } else { -1 }, rad: pd.to_radians() };
        let m = if p.get("drill").get("offset").name().is_empty() { c } else { at.put(xy(p.get("drill").get("offset"))) };
        let mut r = boxed(m.x - hx, m.y - hy, m.x + hx, m.y + hy);
        for g in p.get("primitives").args() {
            let half = size(g.get("width"), 0).max(size(g.get("stroke").get("width"), 0)) / 2;
            for q in outline(g).into_iter().flat_map(|e| [at.put(e.0), at.put(e.1)]) { r = boxed(r.x0.min(q.x - half), r.y0.min(q.y - half), r.x1.max(q.x + half), r.y1.max(q.y + half)) }
        }
        let id = b.model.board.pads.len();
        let name = format!("{}.{}", refd, clean(p.arg(0)));
        b.what.insert((2, id), format!("pad {} [{}]", name, b.nets[net]));
        b.model.board.pads.push(Pad { id, net, l0, l1, r });
        b.pads.push(PadRef { name, pad: id, centre: c, part: fp_index, kind: p.attr("pintype").to_string(), what: p.attr("pinfunction").to_string() });
    }
    // the courtyard's bounding box, as a component envelope of the default height (a rule `height REF MM` sets it)
    let side = if back { "B.CrtYd" } else { "F.CrtYd" };
    let mut ps: Vec<Pt> = vec![];
    for g in x.args() {
        if g.attr("layer") != side { continue }
        match g.name() {
            "fp_rect" | "fp_line" => { ps.push(pl.put(xy(g.get("start")))); ps.push(pl.put(xy(g.get("end")))) }
            "fp_poly" => ps.extend(g.get("pts").all("xy").map(|q| pl.put(xy(q)))),
            "fp_circle" => { let (c, e) = (xy(g.get("center")), xy(g.get("end"))); let r = isqrt(dist2(c, e)).unwrap_or(0) + 1; let c = pl.put(c); ps.push(pt(c.x - r, c.y - r)); ps.push(pt(c.x + r, c.y + r)) }
            _ => {}
        }
    }
    if let (Some(x0), Some(x1), Some(y0), Some(y1)) = (ps.iter().map(|p| p.x).min(), ps.iter().map(|p| p.x).max(), ps.iter().map(|p| p.y).min(), ps.iter().map(|p| p.y).max()) {
        let (z0, z1) = if back { (-b.thickness - DEFAULT_HEIGHT, -b.thickness) } else { (0, DEFAULT_HEIGHT) };
        b.model.boxes.push(Box3 { id: fp_index, x0, y0, z0, x1, y1, z1 });
    }
}
/// A component's height when no rule gives one.
pub const DEFAULT_HEIGHT: Z = 1_000_000;

/// The ampacity given to a path through a filled zone (a plane's own necks are not modelled; see `net_graph`).
pub const PLANE_MA: Z = 20_000;
const JOIN_MA: Z = 1_000_000;

/// The point of a segment nearest the middle of a rectangle.
fn nearest(a: Pt, b: Pt, r: &Rect) -> Pt {
    let (dx, dy, l2) = (b.x - a.x, b.y - a.y, dist2(a, b).max(1));
    let k = (((r.x0 + r.x1) / 2 - a.x) * dx + ((r.y0 + r.y1) / 2 - a.y) * dy).clamp(0, l2);
    pt(a.x + dx * k / l2, a.y + dy * k / l2)
}

/// Where a track's middle line lies in a rectangle, in mm from its start.
pub fn span_rect(t: &Track, r: &Rect) -> Option<(f64, f64)> {
    let mm = |z: Z| z as f64 / 1e6;
    let l = (dist2(t.a, t.b) as f64).sqrt() / 1e6;
    if l <= 0.0 { return None }
    let (mut s0, mut s1) = (0.0f64, l);
    for (o, u, lo, hi) in [(mm(t.a.x), mm(t.b.x - t.a.x) / l, mm(r.x0), mm(r.x1)), (mm(t.a.y), mm(t.b.y - t.a.y) / l, mm(r.y0), mm(r.y1))] {
        if u.abs() < 1e-9 { if o < lo || o > hi { return None } } else { let (p, q) = ((lo - o) / u, (hi - o) / u); s0 = s0.max(p.min(q)); s1 = s1.min(p.max(q)) }
    }
    (s0 <= s1).then_some((s0, s1))
}
/// Where a track's middle line lies in a via's land, in mm from its start.
pub fn span_via(t: &Track, v: &Via) -> Option<(f64, f64)> {
    let mm = |z: Z| z as f64 / 1e6;
    let l = (dist2(t.a, t.b) as f64).sqrt() / 1e6;
    if l <= 0.0 { return None }
    let (ux, uy, dx, dy, r) = (mm(t.b.x - t.a.x) / l, mm(t.b.y - t.a.y) / l, mm(v.c.x - t.a.x), mm(v.c.y - t.a.y), mm(v.dia) / 2.0);
    let (m, off) = (dx * ux + dy * uy, (dx * uy - dy * ux).abs());
    let w = (r * r - off * off).max(0.0).sqrt();
    (off < r && m + w > 0.0 && m - w < l).then(|| ((m - w).max(0.0), (m + w).min(l)))
}

/// What a track's copper touches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Onto { Track(usize, Pt), Via(usize), Pad(usize) }
/// Copper of a net that touches without its middle lines meeting: a wide track that stops short of the next one, one that ends beside
/// another, two that cross. `track` (in `raw_tracks`) at `at`; `w` nm the width of the contact, `d` nm the way from middle line to
/// middle line (or to the land's edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlap { pub track: usize, pub at: Pt, pub onto: Onto, pub w: Z, pub d: Z }

/// The overlaps of a net's tracks that are a way of their own. Tracks that share an end overlap too, round the corner: what the net
/// already joins within the two widths is left out.
pub fn overlaps(b: &Pcb, net: usize) -> Vec<Overlap> {
    let bd = &b.model.board;
    let ids: Vec<usize> = (0..b.raw_tracks.len()).filter(|i| b.raw_tracks[*i].net == net && b.raw_tracks[*i].a != b.raw_tracks[*i].b).collect();
    let t = |k: usize| &b.raw_tracks[ids[k]];
    let vias: Vec<(usize, &Via)> = bd.vias.iter().enumerate().filter(|v| v.1.net == net).collect();
    let pads: Vec<&Pad> = bd.pads.iter().filter(|p| p.net == net).collect();
    let len = |a: Pt, c: Pt| (dist2(a, c) as f64).sqrt();
    // the point of a track nearest to one, and the way to it (nm)
    let foot = |x: &Track, p: Pt| { let k = (((p.x - x.a.x) * (x.b.x - x.a.x) + (p.y - x.a.y) * (x.b.y - x.a.y)) as f64 / dist2(x.a, x.b) as f64).clamp(0.0, 1.0);
        let q = pt(x.a.x + ((x.b.x - x.a.x) as f64 * k).round() as Z, x.a.y + ((x.b.y - x.a.y) as f64 * k).round() as Z); (q, len(p, q)) };
    let cross = |x: &Track, y: &Track| { let (r, s) = ((x.b.x - x.a.x, x.b.y - x.a.y), (y.b.x - y.a.x, y.b.y - y.a.y)); let den = r.0 * s.1 - r.1 * s.0;
        if den == 0 { return None }
        let (ex, ey) = (y.a.x - x.a.x, y.a.y - x.a.y);
        let (k, m) = ((ex * s.1 - ey * s.0) as f64 / den as f64, (ex * r.1 - ey * r.0) as f64 / den as f64);
        ((0.0..=1.0).contains(&k) && (0.0..=1.0).contains(&m)).then(|| pt(x.a.x + (r.0 as f64 * k).round() as Z, x.a.y + (r.1 as f64 * k).round() as Z)) };
    // round ends side by side touch in a lens, as wide as its chord; one that has its middle in the other touches with all its width
    let wide = |d: f64, i: usize, onto: Onto| { let Onto::Track(j, _) = onto else { return t(i).w };
        let (r0, r1) = (t(i).w.min(t(j).w) as f64 / 2.0, t(i).w.max(t(j).w) as f64 / 2.0);
        let m = if d > 0.0 { ((d * d + r0 * r0 - r1 * r1) / (2.0 * d)).max(0.0) } else { 0.0 };
        ((2.0 * (r0 * r0 - m * m).max(0.0).sqrt()) as Z).max(1000) };
    // (the way, track, where, onto what: a track by its place in `ids`)
    let mut found: Vec<(f64, usize, Pt, Onto)> = vec![];
    for i in 0..ids.len() {
        // (more contacts than any board has would not fit in memory)
        if found.len() > 3_000_000 { b.clock.end() }
        if b.clock.spent() { return vec![] }
        let x = t(i);
        for j in i + 1..ids.len() {
            let y = t(j);
            let r = (x.w + y.w) / 2;
            if x.layer != y.layer || x.a.x.min(x.b.x) - r > y.a.x.max(y.b.x) || y.a.x.min(y.b.x) - r > x.a.x.max(x.b.x) || x.a.y.min(x.b.y) - r > y.a.y.max(y.b.y) || y.a.y.min(y.b.y) - r > x.a.y.max(x.b.y) { continue }
            // (an end that lies on the other track joins the two already)
            let ends = |p: Pt| ([x.a, x.b].contains(&p) && on_seg(p, y.a, y.b)) || ([y.a, y.b].contains(&p) && on_seg(p, x.a, x.b));
            if let Some(p) = cross(x, y).filter(|p| !ends(*p)) { found.push((0.0, i, p, Onto::Track(j, p))) }
            for (k, p, m, o) in [(i, x.a, j, y), (i, x.b, j, y), (j, y.a, i, x), (j, y.b, i, x)] { let (q, d) = foot(o, p); if d < r as f64 && !(p == q && ends(p)) { found.push((d, k, p, Onto::Track(m, q))) } }
        }
        for p in [x.a, x.b] {
            for (k, (_, v)) in vias.iter().enumerate() { let d = len(p, v.c) - v.dia as f64 / 2.0; if v.l0 <= x.layer && x.layer <= v.l1 && d > 0.0 && d < x.w as f64 / 2.0 { found.push((d, i, p, Onto::Via(k))) } }
            for (k, pd) in pads.iter().enumerate() { let d = len(p, pt(p.x.clamp(pd.r.x0, pd.r.x1), p.y.clamp(pd.r.y0, pd.r.y1))); if pd.l0 <= x.layer && x.layer <= pd.l1 && d > 0.0 && d < x.w as f64 / 2.0 { found.push((d, i, p, Onto::Pad(k))) } }
        }
    }
    if found.is_empty() { return vec![] }
    // the widest contact first, so two wide tracks are not joined by way of a thin one that touches both
    found.sort_by(|a, b| wide(b.0, b.1, b.3).cmp(&wide(a.0, a.1, a.3)).then(a.0.total_cmp(&b.0)).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    // what lies on each track, from where to where (mm): the vias, the pads, then the track ends
    let mut on: Vec<Vec<(f64, f64, usize)>> = vec![vec![]; ids.len()];
    let mut of: Vec<Vec<usize>> = vec![vec![]; vias.len() + pads.len()];
    let mut end: HashMap<(usize, Pt), usize> = HashMap::new();
    for i in 0..ids.len() { for p in [t(i).a, t(i).b] { end.entry((t(i).layer, p)).or_insert_with(|| { of.push(vec![]); of.len() - 1 }); } }
    for i in 0..ids.len() {
        if b.clock.spent() { return vec![] }
        let x = t(i);
        for (k, (_, v)) in vias.iter().enumerate() { if v.l0 <= x.layer && x.layer <= v.l1 { if let Some((p, q)) = span_via(x, v) { on[i].push((p, q, k)) } } }
        for (k, pd) in pads.iter().enumerate() { if pd.l0 <= x.layer && x.layer <= pd.l1 { if let Some((p, q)) = span_rect(x, &pd.r) { on[i].push((p, q, vias.len() + k)) } } }
        for ((l, p), n) in &end { if *l == x.layer && on_seg(*p, x.a, x.b) { let s = len(x.a, *p) / 1e6; on[i].push((s, s, *n)) } }
        for (_, _, n) in &on[i] { of[*n].push(i) }
    }
    let gap = |s: f64, x: &(f64, f64, usize)| (x.0 - s).max(s - x.1).max(0.0);
    let mut out = vec![];
    for (d, i, p, onto) in found {
        let s = len(t(i).a, p) / 1e6;
        let (goal, most) = match onto { Onto::Track(j, _) => (None, t(i).w + t(j).w), Onto::Via(k) => (Some(k), 2 * t(i).w), Onto::Pad(k) => (Some(vias.len() + k), 2 * t(i).w) };
        let most = most as f64 / 1e6;
        // the nearest first, no further than the two widths
        let (mut open, mut done): (Vec<(f64, usize)>, Vec<usize>) = (on[i].iter().map(|x| (gap(s, x), x.2)).filter(|x| x.0 <= most).collect(), vec![]);
        let mut joined = false;
        while let Some(k) = (0..open.len()).min_by(|a, b| open[*a].0.total_cmp(&open[*b].0)) {
            if b.clock.spent() { return vec![] }
            let (way, n) = open.swap_remove(k);
            if done.contains(&n) { continue }
            done.push(n);
            joined = match onto { Onto::Track(j, q) => { let e = len(t(j).a, q) / 1e6; on[j].iter().any(|x| x.2 == n && way + gap(e, x) <= most) } _ => goal == Some(n) };
            if joined { break }
            for k in &of[n] { for x in on[*k].iter().filter(|x| x.2 == n) { for y in &on[*k] { let w = way + (y.0 - x.1).max(x.0 - y.1).max(0.0); if w <= most && !done.contains(&y.2) { open.push((w, y.2)) } } } }
        }
        if joined { continue }
        let place = match onto { Onto::Track(_, q) => q, Onto::Via(k) => vias[k].1.c, Onto::Pad(k) => { let r = &pads[k].r; pt((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2) } };
        if bd.fills.iter().any(|f| f.net == net && f.layer == t(i).layer && inside_eo(&f.poly, p) && inside_eo(&f.poly, place)) { continue }
        let n = match goal { Some(n) => n, None => { of.push(vec![]); of.len() - 1 } };
        on[i].push((s, s, n)); of[n].push(i);
        if let Onto::Track(j, q) = onto { let e = len(t(j).a, q) / 1e6; on[j].push((e, e, n)); of[n].push(j) }
        out.push(Overlap { track: ids[i], at: p, onto: match onto { Onto::Track(j, q) => Onto::Track(ids[j], q), Onto::Via(k) => Onto::Via(vias[k].0), Onto::Pad(k) => Onto::Pad(pads[k].id) }, w: wide(d, i, onto), d: d as Z });
    }
    out
}

/// The most edges a graph is given: beyond it the rest are left out, and whoever asked has to look.
pub const MOST_EDGES: usize = 5_000_000;
/// A net's copper as a graph: nodes are pads, vias, zone fills and track ends; an edge is `(u, v, ampacity mA, length nm)`.
///  - a track is cut at every track end and via of the net lying on its centre line, each piece an edge of the track's ampacity
///    (`trace_ampacity`) and floor length;
///  - tracks whose copper touches elsewhere (`overlaps`) are joined there, at the ampacity of the contact's width;
///  - a track end or via inside a pad joins it (no limit, no length); a pad a track crosses cuts it, as a via does; a track end on a via joins it at the barrel's ampacity
///    (`via_ampacity`), so vias in parallel add up and one via is a neck;
///  - everything of the net inside one zone fill on its layer (a pad also when the fill's thermal spokes reach into it) is joined pairwise at `PLANE_MA`, by the straight distance between
///    the two (a lower bound of the way through the plane).
pub struct NetGraph { pub n: usize, pub edges: Vec<(usize, usize, Z, Z)>, pub pad_node: HashMap<usize, usize> }

pub fn net_graph(b: &Pcb, net: usize) -> NetGraph {
    let bd = &b.model.board;
    let mut n = 0usize;
    let mut edges: Vec<(usize, usize, Z, Z)> = vec![];
    let mut pad_node: HashMap<usize, usize> = HashMap::new();
    let pads: Vec<&Pad> = bd.pads.iter().filter(|p| p.net == net).collect();
    for p in &pads { pad_node.insert(p.id, n); n += 1 }
    let vias: Vec<(usize, &Via)> = bd.vias.iter().enumerate().filter(|v| v.1.net == net).collect();
    let via_node: Vec<usize> = vias.iter().map(|_| { n += 1; n - 1 }).collect();
    let mut point: HashMap<(usize, Pt), usize> = HashMap::new();
    let tracks: Vec<(usize, &Track)> = b.raw_tracks.iter().enumerate().filter(|t| t.1.net == net).collect();
    for (_, t) in &tracks { for e in [t.a, t.b] { point.entry((t.layer, e)).or_insert_with(|| { n += 1; n - 1 }); } }
    let len = |a: Pt, c: Pt| isqrt(dist2(a, c)).unwrap_or(0);
    // copper that touches between the ends: a cut in both, and the way across
    let mut cuts: HashMap<usize, Vec<(Pt, usize)>> = HashMap::new();
    for o in overlaps(b, net) {
        let mut cut = |track: usize, p: Pt| { let k = *point.entry((b.raw_tracks[track].layer, p)).or_insert_with(|| { n += 1; n - 1 }); cuts.entry(track).or_default().push((p, k)); k };
        let i = cut(o.track, o.at);
        match o.onto {
            Onto::Track(j, q) => { let j = cut(j, q); if i != j { edges.push((i, j, trace_ampacity(o.w), o.d)) } }
            Onto::Via(v) => if let Some(k) = vias.iter().position(|x| x.0 == v) { edges.push((i, via_node[k], via_ampacity(b.drills[v]), o.d)) },
            Onto::Pad(p) => edges.push((i, pad_node[&p], trace_ampacity(o.w), o.d)),
        }
    }
    // tracks, cut where another end or a via sits on them
    for (ti, t) in &tracks {
        let mut on: Vec<(Z, usize)> = point.iter().filter(|((l, p), _)| *l == t.layer && on_seg(*p, t.a, t.b)).map(|((_, p), i)| (dist2(t.a, *p), *i)).collect();
        // a pad the track runs across without ending in it (a row of pins strapped by one track) cuts it where it passes nearest the
        // pad's middle: copper on both sides of the pad, and the way to the pad as long from either end as it is
        on.extend(pads.iter().filter(|pd| pd.l0 <= t.layer && t.layer <= pd.l1 && !pd.r.has(t.a) && !pd.r.has(t.b) && !seg_avoids_rect(t.a, t.b, &pd.r)).map(|pd| (dist2(t.a, nearest(t.a, t.b, &pd.r)), pad_node[&pd.id])));
        on.extend(vias.iter().zip(&via_node).filter(|((_, v), _)| v.l0 <= t.layer && t.layer <= v.l1 && on_seg(v.c, t.a, t.b) && !point.contains_key(&(t.layer, v.c))).map(|((_, v), i)| (dist2(t.a, v.c), *i)));
        on.extend(cuts.get(ti).into_iter().flatten().map(|(p, i)| (dist2(t.a, *p), *i)));
        on.sort();
        for w in on.windows(2) { if w[0].1 != w[1].1 { edges.push((w[0].1, w[1].1, trace_ampacity(t.w), isqrt(w[1].0).unwrap_or(0) - isqrt(w[0].0).unwrap_or(0))) } }
    }
    // joins
    for ((layer, p), i) in &point {
        for pd in &pads { if pd.l0 <= *layer && *layer <= pd.l1 && pd.r.has(*p) { edges.push((*i, pad_node[&pd.id], JOIN_MA, 0)) } }
        for ((vi, v), vn) in vias.iter().zip(&via_node) { if v.l0 <= *layer && *layer <= v.l1 && dist2(v.c, *p) <= (v.dia / 2) * (v.dia / 2) { edges.push((*i, *vn, via_ampacity(b.drills[*vi]), 0)) } }
    }
    for ((vi, v), vn) in vias.iter().zip(&via_node) { for pd in &pads { if pd.l0 <= v.l1 && v.l0 <= pd.l1 && pd.r.has(v.c) { edges.push((*vn, pad_node[&pd.id], via_ampacity(b.drills[*vi]), 0)) } } }
    // planes
    for f in bd.fills.iter().filter(|f| f.net == net) {
        let mut inside: Vec<(usize, Pt)> = vec![];
        for ((layer, p), i) in &point { if *layer == f.layer && inside_eo(&f.poly, *p) { inside.push((*i, *p)) } }
        for ((_, v), vn) in vias.iter().zip(&via_node) { if v.l0 <= f.layer && f.layer <= v.l1 && inside_eo(&f.poly, v.c) { inside.push((*vn, v.c)) } }
        // a pad in a zone: the fill runs over it, or stops short and reaches in with thermal spokes (fill corners inside the pad)
        for pd in &pads { let c = pt((pd.r.x0 + pd.r.x1) / 2, (pd.r.y0 + pd.r.y1) / 2); if pd.l0 <= f.layer && f.layer <= pd.l1 && (inside_eo(&f.poly, c) || f.poly.iter().any(|v| pd.r.has(*v))) { inside.push((pad_node[&pd.id], c)) } }
        inside.sort();
        for i in 0..inside.len() { if edges.len() > MOST_EDGES { break } for j in i + 1..inside.len() { edges.push((inside[i].0, inside[j].0, PLANE_MA, len(inside[i].1, inside[j].1))) } }
    }
    edges.sort();
    NetGraph { n, edges, pad_node }
}

/// A board's rules: one per line, names and millimetres, `#` starts a comment. Read into IR specs against the board:
/// ```text
/// moat ID X0 Y0 X1 Y1 [LAYER0 LAYER1]                  no copper in the rectangle (all copper layers by default)
/// return ID NET LAYER REFNET REFLAYER                   NET's tracks on LAYER run over REFNET copper on REFLAYER
/// stitch ID NET REFNET DMAX                             every via of NET has a REFNET via within DMAX
/// loop ID AMAX_MM2 NET LAYER0 LAYER1 SENSNET KX0 KY0 KX1 KY1 PAD PAD PAD...
/// keepout3d ID                                          component envelopes do not interpenetrate
/// schematic                                             also check the drawing invariants of the board's schematic
/// height REF MM                                         a component's height (default 1 mm)
/// creep ID REQ PAD_A PAD_B SX0 SY0 SX1 SY1              creepage from PAD_A to PAD_B round the slot is at least REQ
/// creep3 ID REQ PAD_A PAD_B SX0 SY0 SX1 SY1             the same over both faces and through the board's thickness
/// pdn ID NET SRC_PAD DST_PAD MILLIAMPS
/// decap ID NET SRC_PAD CAP_PAD PIN_PAD MAXDIST SLACK
/// imp ID NET LAYER ETCH ZLO_OHM ZHI_OHM W_MM:Z_OHM W_MM:Z_OHM...
/// skew ID NETP NETN TPD_LO TPD_HI BUDGET                ps/mm, ps/mm, ps
/// stack ..., divider ..., thermal ...                   integer fields as in the IR
/// load, source, limit, auto                             read by `derive` (the checks that need no rules)
/// ```
/// Errors (an unknown net, pad or layer) are returned as lines; a rule with an error is left out.
pub fn rules(b: &mut Pcb, text: &str) -> Vec<String> {
    let mut errs = vec![];
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() { continue }
        match rule(b, &t) { Ok(Some(s)) => b.model.specs.push(s), Ok(None) => {}, Err(e) => errs.push(format!("line {}: {}", ln + 1, e)) }
    }
    errs
}

fn rule(b: &mut Pcb, t: &[&str]) -> Result<Option<Spec>, String> {
    let id = |i: usize| t.get(i).and_then(|s| s.parse::<usize>().ok()).ok_or(format!("{}: field {} is not a number", t[0], i));
    let d = |i: usize| t.get(i).and_then(|s| nm(s)).filter(|v| v.abs() <= FAR).ok_or(format!("{}: field {} is not a length", t[0], i));
    // (a product of three still fits)
    let int = |i: usize| t.get(i).and_then(|s| s.parse::<Z>().ok()).filter(|v| v.abs() <= 1_000_000_000_000).ok_or(format!("{}: field {} is not an integer", t[0], i));
    let net = |i: usize| t.get(i).and_then(|s| b.net(s)).ok_or(format!("{}: no net {}", t[0], t.get(i).unwrap_or(&"")));
    let layer = |i: usize| t.get(i).and_then(|s| b.layer(s)).ok_or(format!("{}: no copper layer {}", t[0], t.get(i).unwrap_or(&"")));
    let pad = |i: usize| t.get(i).and_then(|s| b.pad(s)).cloned().ok_or(format!("{}: no pad {}", t[0], t.get(i).unwrap_or(&"")));
    let rect = |i: usize| -> Result<Rect, String> { let (x0, y0, x1, y1) = (d(i)?, d(i + 1)?, d(i + 2)?, d(i + 3)?); Ok(Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))) };
    let iv = |i: usize| -> Result<I, String> { Ok(I::new(int(i)?, int(i + 1)?)) };
    let graph = |i: usize| -> Result<NetGraph, String> { let g = net_graph(b, net(i)?); if g.edges.len() > MOST_EDGES { Err(format!("{}: too much copper on {} to walk", t[0], t[i])) } else { Ok(g) } };
    Ok(Some(match t[0] {
        "moat" => { let (l0, l1) = if t.len() >= 8 { (layer(6)?, layer(7)?) } else { (0, b.layers.len() - 1) }; Spec::Moat(Moat { id: id(1)?, r: rect(2)?, l0, l1 }) }
        "return" => Spec::Ret(ReturnSpec { id: id(1)?, net: net(2)?, layer: layer(3)?, ref_net: net(4)?, ref_layer: layer(5)? }),
        "stitch" => Spec::Stitch(StitchSpec { id: id(1)?, net: net(2)?, ref_net: net(3)?, dmax: d(4)? }),
        "loop" => {
            let poly = (11..t.len()).map(|i| pad(i).map(|p| p.centre)).collect::<Result<Vec<Pt>, String>>()?;
            // mm² to twice nm²
            Spec::Loop(LoopSpec { id: id(1)?, amax2: t.get(2).and_then(|s| nm(s)).filter(|v| (0..=10_000_000_000_000).contains(v)).ok_or("loop: field 2 is not an area")? * 2_000_000, net: net(3)?, l0: layer(4)?, l1: layer(5)?, sens: net(6)?, keep: rect(7)?, poly })
        }
        "keepout3d" => Spec::Keepout3d(id(1)?),
        k if super::derive::WORDS.contains(&k) => return Ok(None),
        "schematic" => return Ok(None), // read by `check_file`: the sheet beside the board
        "height" => {
            let (r, h) = (t.get(1).copied().unwrap_or(""), d(2)?);
            let i = b.refs.iter().position(|x| x == r).ok_or(format!("height: no footprint {r}"))?;
            for bx in b.model.boxes.iter_mut().filter(|bx| bx.id == i) { if bx.z0 >= 0 { bx.z1 = bx.z0 + h } else { bx.z0 = bx.z1 - h } }
            return Ok(None)
        }
        // `creep`: along one face. `creep3`: over both faces and through the board's thickness; the pads are on opposite faces
        // when one is on the front only and the other on the back only (a through-hole pad is on both)
        "creep" | "creep3" => {
            // the conductors as the rule orders them, the one on the slot's low-x side first
            let (pa, pb) = (pad(3)?, pad(4)?);
            let (p, q) = (pa.centre, pb.centre);
            let (a, c) = if p.x <= q.x { (p, q) } else { (q, p) };
            let base = CreepSpec { id: id(1)?, req: d(2)?, a, b: c, slot: rect(5)? };
            if t[0] == "creep" { Spec::Creep(base) } else {
                let last = b.layers.len() - 1;
                let face = |r: &PadRef| { let p = &b.model.board.pads[r.pad]; if p.l1 == 0 { Some(false) } else if p.l0 == last && last > 0 { Some(true) } else { None } };
                let opposite = matches!((face(&pa), face(&pb)), (Some(x), Some(y)) if x != y);
                Spec::Creep3(Creep3Spec { base, t: b.thickness, opposite })
            }
        }
        "pdn" => {
            let g = graph(2)?;
            let (s, e) = (pad(3)?, pad(4)?);
            let node = |p: &PadRef| g.pad_node.get(&p.pad).copied().ok_or(format!("pdn: pad {} is not on net {}", p.name, t[2]));
            Spec::Pdn(PdnSpec { id: id(1)?, n: g.n, src: node(&s)?, dst: node(&e)?, req: int(5)?, edges: g.edges.iter().map(|e| (e.0, e.1, e.2)).collect() })
        }
        "decap" => {
            let g = graph(2)?;
            let node = |i: usize| -> Result<usize, String> { let p = pad(i)?; g.pad_node.get(&p.pad).copied().ok_or(format!("decap: pad {} is not on net {}", p.name, t[2])) };
            Spec::Decap(DecapSpec { id: id(1)?, n: g.n, src: node(3)?, cap: node(4)?, pin: node(5)?, max_dist: d(6)?, slack: d(7)?, edges: g.edges.iter().map(|e| (e.0, e.1, e.3)).collect() })
        }
        "imp" => {
            let ohm = |s: &str| nm(s).map(|v| v / 1000).ok_or(format!("imp: {s} is not an impedance"));
            let table = t[7.min(t.len())..].iter().map(|k| { let (w, z) = k.split_once(':').ok_or(format!("imp: {k} is not WIDTH:OHMS"))?; Ok((nm(w).ok_or(format!("imp: {w} is not a width"))?, ohm(z)?)) }).collect::<Result<Vec<_>, String>>()?;
            Spec::Imp(ImpSpec { id: id(1)?, net: net(2)?, layer: layer(3)?, etch: d(4)?, target: I::new(ohm(t.get(5).unwrap_or(&""))?, ohm(t.get(6).unwrap_or(&""))?), table })
        }
        // ps/mm is 1000 zs/nm; a picosecond is 10^9 zs
        "skew" => { let ps = |i: usize| -> Result<Z, String> { Ok(d(i)? / 1000) }; Spec::Skew(SkewSpec { id: id(1)?, net_p: net(2)?, net_n: net(3)?, tpd: I::new(ps(4)?, ps(5)?), budget: d(6)? * 1000 }) }
        "stack" => Spec::Stack(StackSpec { id: id(1)?, gap: iv(2)?, links: (4..t.len()).step_by(3).map(|i| Ok((int(i)?, iv(i + 1)?))).collect::<Result<Vec<_>, String>>()? }),
        "divider" => Spec::Divider(DividerSpec { id: id(1)?, vin: iv(2)?, r1: iv(4)?, r2: iv(6)?, adc: iv(8)? }),
        "thermal" => Spec::Thermal(ThermalSpec { id: id(1)?, ta: iv(2)?, vin: iv(4)?, vout: iv(6)?, iload: iv(8)?, theta: iv(10)?, tj_max: int(12)? }),
        other => return Err(format!("unknown rule {other}")),
    }))
}

/// A schematic sheet read by `sch_audit::sheet` as an IR sheet. Names (symbol references, pin numbers, pin types, net names) are
/// numbered through `names`, shared between the sheets of one comparison so the same name has the same number in both.
///  - a wire is one node; a symbol pin is a node at its tip, keyed by (reference, pin number);
///  - net labels of every kind are labels; a power symbol is a label named by its value at its pin, and a `PowerSym` for the
///    orientation rule (ground-like names down, supplies up); power symbols are not pins of the netlist;
///  - the boxes are the symbols' bodies; the grid is KiCad's 1.27 mm.
pub fn sheet(path: &str, bytes: &[u8], names: &mut Vec<String>) -> Sheet {
    use super::super::sch_audit;
    let m = sch_audit::sheet(path, bytes);
    let q = |v: f64| near((v * 1e6).round() as Z);
    let p2 = |p: (f64, f64)| pt(q(p.0), q(p.1));
    let mut name = |s: &str| -> usize { match names.iter().position(|n| n == s) { Some(i) => i, None => { names.push(s.to_string()); names.len() - 1 } } };
    let mut sh = Sheet { grid: 1_270_000, ..Default::default() };
    let mut node = 0usize;
    for (i, w) in m.wires.iter().enumerate() { sh.wires.push(Wire { id: i, node, a: p2(w.a), b: p2(w.b) }); node += 1 }
    for (i, l) in m.labels.iter().enumerate() { sh.labels.push(SLabel { id: i, node, name: name(&format!("net:{}", l.text)), pos: p2(l.at) }); node += 1 }
    for (i, s) in m.symbols.iter().enumerate() {
        if s.power {
            for pin in &s.pins {
                sh.labels.push(SLabel { id: m.labels.len() + i, node, name: name(&format!("net:{}", s.value)), pos: p2(pin.at) }); node += 1;
                sh.powers.push(PowerSym { id: i, kind: if sch_audit::power_down(&s.value) { 0 } else { 1 }, pin: p2(pin.at), body: p2(s.body.centre()) });
            }
            continue
        }
        let sym = name(&format!("sym:{}", s.refd));
        for pin in &s.pins { sh.pins.push(SPin { node, sym, pin: name(&format!("pin:{}", pin.number)), etype: name(&format!("type:{}", pin.ty)), pos: p2(pin.at) }); node += 1 }
        sh.boxes.push((i, Rect::new(q(s.body.x0), q(s.body.y0), q(s.body.x1), q(s.body.y1))));
    }
    sh.juncs = m.junctions.iter().map(|j| p2(*j)).collect();
    sh.n = node;
    sh
}
