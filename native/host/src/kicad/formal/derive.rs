//! Board checks nobody has to write rules for (docs/board-checks.md). The other checks of this module wait for a rules file that
//! names pads and layers; these read what to check off the board: its supply pins (the pin types KiCad writes on the pads), its
//! capacitors to ground and its differential pairs (net names), afresh at every run, so they never go stale as the board is edited.
//!
//!  - `decap`: every supply pin has a capacitor to ground near it, measured along the net's copper;
//!  - `return`: a differential pair runs over an unbroken plane, on the layer next to it;
//!  - `stitch`: where a pair changes plane with a via, a ground via is near;
//!  - `skew`: the two sides of a pair are about as long, between the same two parts;
//!  - `supply`: the copper of a supply carries the currents its parts draw. Only for the currents a person or an agent declares:
//!    a board file does not say them.
//!
//! Distances are exact over the copper graph of `extract::net_graph` (`graph::sssp`), whose ways through a plane are straight lines:
//! a distance reported as too long is at least that long. The limits are defaults, and which nets are pairs or supplies is read from
//! names and pin types, so a finding is a warning. What could not be checked is said, never passed over.
use super::extract::{mm, net_graph_rated, nm, NetGraph, Pcb};
use super::geom::{dist2, Pt, Rect};
use super::graph::{components, sssp};
use super::interval::isqrt;
use super::pcb::{Fill, Track};
use super::polygon::inside_eo;
use super::power::{pdn_analyse, trace_ampacity, PdnSpec};
use super::super::findings::{Anchor, Finding};
use super::Z;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The findings source of these checks, and its name in the list.
pub const SOURCE: &str = "layout";
pub const LABEL: &str = "Board checks";
/// The first words of the lines of a `.kicad_formal` file that are for these checks:
/// ```text
/// load REF NET MA                  the part draws this current from this net (all its pins on the net together)
/// source NET PAD                   where the net is fed (default: its pads of pin type power_out)
/// limit decap|return|stitch|skew MM
/// auto off [CHECK [NAME]]          no such check (all of them, one, or one for a part or a net)
/// ```
pub const WORDS: [&str; 4] = ["load", "source", "limit", "auto"];
const CHECKS: [&str; 5] = ["decap", "return", "stitch", "skew", "supply"];

const MM: Z = 1_000_000;
/// How far along a net the return path is looked at: finer than any gap between two planes a fabricator makes.
const STEP: Z = 100_000;
/// Copper this near a via or pad of the net itself is not held to the return path: the plane has to open there.
const OPENING: Z = 500_000;
/// Nets larger than this are not walked (the copper graph of a plane joins everything on it pairwise).
const MAX_NODES: usize = 2500;
const MAX_EDGES: usize = 600_000;
const JOIN_MA: Z = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings { pub decap: Z, pub ret: Z, pub stitch: Z, pub skew: Z, pub loads: Vec<(String, String, Z)>, pub sources: Vec<(String, String)>, pub off: Vec<(String, String)> }
impl Default for Settings {
    /// 10 mm from pin to capacitor; 3 mm without a plane; a ground via within 3 mm; 3.8 mm between the sides of a pair (USB 2.0's 150 mil).
    fn default() -> Self { Settings { decap: 10 * MM, ret: 3 * MM, stitch: 3 * MM, skew: 3_800_000, loads: vec![], sources: vec![], off: vec![] } }
}
impl Settings {
    /// These checks' lines of a rules file, and what is wrong with them.
    pub fn read(text: &str) -> (Settings, Vec<String>) {
        let (mut s, mut errs) = (Settings::default(), vec![]);
        for (i, line) in text.lines().enumerate() {
            let t: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
            let len = |v: &str| nm(v).filter(|v| *v > 0);
            match t.as_slice() {
                ["load", r, n, ma] => match ma.parse::<Z>() { Ok(ma) if ma > 0 && ma < JOIN_MA => s.loads.push((r.to_string(), n.to_string(), ma)), _ => errs.push(format!("line {}: load: {ma} is not a current in whole mA", i + 1)) },
                ["source", n, p] => s.sources.push((n.to_string(), p.to_string())),
                ["limit", k, v] => match (*k, len(v)) {
                    ("decap", Some(v)) => s.decap = v, ("return", Some(v)) => s.ret = v, ("stitch", Some(v)) => s.stitch = v, ("skew", Some(v)) => s.skew = v,
                    (_, None) => errs.push(format!("line {}: limit: {v} is not a length in mm", i + 1)),
                    _ => errs.push(format!("line {}: limit: no check {k}", i + 1)),
                },
                ["auto", "off"] => s.off.push((String::new(), String::new())),
                ["auto", "off", k, r @ ..] if CHECKS.contains(k) && r.len() < 2 => s.off.push((k.to_string(), r.first().unwrap_or(&"").to_string())),
                [k, ..] if WORDS.contains(k) => errs.push(format!("line {}: {} is not understood", i + 1, t.join(" "))),
                _ => {}
            }
        }
        (s, errs)
    }
    fn on(&self, check: &str, names: &[&str]) -> bool { !self.off.iter().any(|(k, n)| (k.is_empty() || k == check) && (n.is_empty() || names.iter().any(|x| x == n || leaf(x) == n))) }
}

/// What was looked at, so an empty list can be told from nothing to check.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked { pub pins: usize, pub pairs: usize, pub supplies: usize }
#[derive(Clone, Debug, Default)]
pub struct Report { pub findings: Vec<Finding>, pub checked: Checked }
impl Report {
    /// Nothing on the board is of these checks' concern: they need no place in the list.
    pub fn idle(&self) -> bool { self.findings.is_empty() && self.checked == Checked::default() }
}

// Names ----------------------------------------------------------------------------------------------------------------------------

/// A net's own name, without its sheet: "/Power/+3V3" is "+3V3".
fn leaf(net: &str) -> &str { net.rsplit('/').next().filter(|l| !l.is_empty()).unwrap_or(net) }
pub fn is_ground(net: &str) -> bool { let n = leaf(net).to_ascii_uppercase(); n.contains("GND") || n.starts_with("VSS") || n == "0V" }
/// A supply by its name ("+3V3", "VCC", "VBUS"), for a board whose pads carry no pin types.
fn supply_name(net: &str) -> bool {
    let n = leaf(net).to_ascii_uppercase();
    n.strip_prefix('+').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) || ["VCC", "VDD", "VBUS", "VBAT", "VSYS"].iter().any(|p| n.starts_with(p))
}
fn letters(r: &str) -> &str { r.trim_end_matches(|c: char| c.is_ascii_digit()) }
/// A connector, test point or jumper, by its reference or its footprint's library: its supply pins pass a supply on, nothing in it
/// switches.
fn passes_on(r: &str, lib: &str) -> bool { matches!(letters(r), "J" | "P" | "CN" | "CON" | "X" | "TP" | "JP" | "H" | "BT" | "SW" | "F" | "FB" | "MH" | "BUS") || lib.starts_with("Connector") }

/// The other half of a differential pair's positive net: the names it may have. Only names that say a fast signal: an amplifier's
/// `IN+`/`IN-` or a battery's terminals are not a transmission line.
fn mates(net: &str) -> Vec<String> {
    // KiCad names an unlabelled net after a pin: "Net-(J1-D+)"
    let (body, end) = match net.strip_suffix(')') { Some(b) => (b, ")"), None => (net, "") };
    let last = |stem: &str| -> String { stem.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("").to_ascii_uppercase() };
    // a data or clock line by the last word of its name, digits aside ("USB_D", "U1D", "ETH_TX0", "CLK")
    let fast = |stem: &str| {
        let w = last(stem); let w = letters(&w);
        w == "D" || w == "CK" || ["USBD", "USB", "HSD", "TX", "RX", "TXD", "RXD", "TD", "RD", "CLK", "DQS", "TMDS", "LVDS", "MDI", "TRD"].iter().any(|k| w.ends_with(k))
            || w.strip_suffix('D').is_some_and(|r| r.ends_with(|c: char| c.is_ascii_digit()))
    };
    let slow = |stem: &str| {
        let w = last(stem); let w = letters(&w);
        matches!(w, "" | "IN" | "OUT" | "V" | "CS" | "BAT" | "SHUNT" | "AIN" | "SPK" | "HP" | "MIC" | "M" | "COIL" | "LED" | "FB" | "REF" | "TC" | "RTD") || ["VIN", "VOUT", "VBAT", "SENSE", "SNS", "AUDIO", "MOTOR"].iter().any(|k| w.contains(k))
    };
    let mk = |stem: &str, tails: &[&str]| tails.iter().map(|t| format!("{stem}{t}{end}")).collect::<Vec<_>>();
    if let Some(s) = body.strip_suffix('+') { return if fast(s) { mk(s, &["-"]) } else { vec![] } }
    for (p, n) in [("_P", "_N"), ("_p", "_n")] { if let Some(s) = body.strip_suffix(p) { return if slow(s) { vec![] } else { mk(s, &[n]) } } }
    for (p, n) in [("DP", ["DM", "DN"]), ("dp", ["dm", "dn"])] {
        if let Some(s) = body.strip_suffix(p) { if s.is_empty() || !s.ends_with(|c: char| c.is_ascii_alphabetic()) || last(s).ends_with("USB") { return mk(s, &n) } }
    }
    match body.strip_suffix('P') { Some(s) if fast(s) && !s.ends_with(|c: char| !c.is_ascii_alphanumeric()) => mk(s, &["N"]), _ => vec![] }
}

// The board's parts -----------------------------------------------------------------------------------------------------------------

struct Pair { p: usize, n: usize, name: String }

/// What the checks share about a board.
struct View<'a> {
    b: &'a Pcb,
    ground: Vec<bool>,
    supply: Vec<bool>,
    /// pads (indices in `b.pads`) of each net
    pads: Vec<Vec<usize>>,
    /// ground and supply fills of each layer, with their boxes
    planes: Vec<Vec<(Rect, &'a Fill)>>,
    /// parts left out of a check, and why
    skipped: Vec<String>,
}
impl<'a> View<'a> {
    fn new(b: &'a Pcb) -> Self {
        let ground: Vec<bool> = b.nets.iter().map(|n| is_ground(n)).collect();
        let mut supply: Vec<bool> = b.nets.iter().zip(&ground).map(|(n, g)| !g && supply_name(n)).collect();
        let mut pads = vec![vec![]; b.nets.len()];
        for (i, p) in b.pads.iter().enumerate() {
            let net = b.model.board.pads[p.pad].net;
            pads[net].push(i);
            if p.kind.starts_with("power_") && net != 0 && !ground[net] { supply[net] = true }
        }
        let mut planes = vec![vec![]; b.layers.len()];
        for f in b.model.board.fills.iter().filter(|f| ground[f.net] || supply[f.net]) {
            let (Some(x0), Some(x1), Some(y0), Some(y1)) = (f.poly.iter().map(|p| p.x).min(), f.poly.iter().map(|p| p.x).max(), f.poly.iter().map(|p| p.y).min(), f.poly.iter().map(|p| p.y).max()) else { continue };
            planes[f.layer].push((Rect::new(x0, y0, x1, y1), f));
        }
        View { b, ground, supply, pads, planes, skipped: vec![] }
    }
    fn net_of(&self, pad: usize) -> usize { self.b.model.board.pads[self.b.pads[pad].pad].net }
    fn passes_on(&self, pad: usize) -> bool { let i = self.b.pads[pad].part; passes_on(&self.b.refs[i], &self.b.libs[i]) }
    fn part(&self, pad: usize) -> &'a str { &self.b.refs[self.b.pads[pad].part] }
    /// A net by the name a person writes: whole, or without its sheet when only one net is called so.
    fn net(&self, name: &str) -> Option<usize> {
        self.b.net(name).filter(|n| *n != 0).or_else(|| { let mut m = (1..self.b.nets.len()).filter(|i| leaf(&self.b.nets[*i]) == name); match (m.next(), m.next()) { (Some(i), None) => Some(i), _ => None } })
    }
    /// A net's copper, unless it is too large to walk. An inner track is rated at half an outer one's current (IPC-2221).
    fn graph(&mut self, net: usize) -> Option<NetGraph> {
        let bd = &self.b.model.board;
        let last = self.b.layers.len() - 1;
        let nodes = self.pads[net].len() + bd.vias.iter().filter(|v| v.net == net).count() + 2 * self.b.raw_tracks.iter().filter(|t| t.net == net).count();
        let g = (nodes <= MAX_NODES).then(|| net_graph_rated(self.b, net, &|l, w| if l == 0 || l == last { trace_ampacity(w) } else { trace_ampacity(w) / 2 })).filter(|g| g.edges.len() <= MAX_EDGES);
        if g.is_none() { self.skipped.push(format!("{}: too much copper to walk", leaf(&self.b.nets[net]))) }
        g
    }
    fn pairs(&self) -> Vec<Pair> {
        let id: HashMap<&str, usize> = self.b.nets.iter().enumerate().skip(1).map(|(i, n)| (n.as_str(), i)).collect();
        let routed: BTreeSet<usize> = self.b.raw_tracks.iter().map(|t| t.net).collect();
        let signal = |n: usize| !self.ground[n] && !self.supply[n] && routed.contains(&n);
        let mut v: Vec<Pair> = (1..self.b.nets.len()).filter(|p| signal(*p)).filter_map(|p| {
            let n = mates(&self.b.nets[p]).iter().find_map(|m| id.get(m.as_str()).copied()).filter(|n| signal(*n))?;
            Some(Pair { p, n, name: format!("{} / {}", leaf(&self.b.nets[p]), leaf(&self.b.nets[n])) })
        }).collect();
        v.sort_by(|a, b| self.b.nets[a.p].cmp(&self.b.nets[b.p]));
        v
    }
}

fn lengths(g: &NetGraph) -> Vec<(usize, usize, Z)> { g.edges.iter().map(|e| (e.0, e.1, e.3)).collect() }
/// Longer than any way through these edges.
fn far(es: &[(usize, usize, Z)]) -> Z { 1 + es.iter().map(|e| e.2.max(0)).sum::<Z>() }
/// The distance along the copper from the nearest of `from` to every node (None: not joined).
fn reach(g: &NetGraph, from: &[usize]) -> Vec<Option<Z>> {
    // one node more, joined to every start at no length
    let mut es = lengths(g);
    es.extend(from.iter().map(|f| (g.n, *f, 0)));
    let inf = far(&es);
    sssp(g.n + 1, &es, g.n, inf).map_or_else(|| vec![None; g.n], |d| d.into_iter().take(g.n).map(|v| (v < inf).then_some(v)).collect())
}
fn f(v: Z) -> f64 { v as f64 / 1e6 }
/// A length for a person, in tenths of a millimetre.
fn len(v: Z) -> String { format!("{:.1} mm", f(v)) }
fn place(p: Pt) -> String { format!("({}, {})", mm(p.x), mm(p.y)) }
/// A finding's anchor. Its text is what the finding's id is made of: what it is about, and no measured number.
fn anchor(text: String, p: Pt) -> Anchor { Anchor { doc: "pcb".into(), text, x: f(p.x), y: f(p.y), at: true, ..Default::default() } }
fn warn(rule: &str, title: String, detail: String, anchors: Vec<Anchor>, fix: String) -> Finding { Finding { source: SOURCE.into(), severity: "warning".into(), rule: rule.into(), title, detail, anchors, fix, ..Default::default() } }
fn some(v: &[String], most: usize) -> String { let s = v.iter().take(most).cloned().collect::<Vec<_>>().join(", "); if v.len() > most { format!("{s} and {} more", v.len() - most) } else { s } }

// The checks -------------------------------------------------------------------------------------------------------------------------

fn decap(v: &mut View, s: &Settings, out: &mut Report) {
    let b = v.b;
    // capacitors between a supply and ground: supply net -> the pads on it
    let mut nets: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    for (i, p) in b.pads.iter().enumerate() { if letters(v.part(i)) == "C" { nets.entry(p.part).or_default().insert(v.net_of(i)); } }
    let mut caps: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, p) in b.pads.iter().enumerate() {
        let (net, Some(ns)) = (v.net_of(i), nets.get(&p.part)) else { continue };
        if ns.len() == 2 && !v.ground[net] && ns.iter().any(|n| v.ground[*n]) { caps.entry(net).or_default().push(i) }
    }
    for net in 1..b.nets.len() {
        if !v.supply[net] || v.pads[net].len() < 2 { continue }
        let name = &b.nets[net];
        let mut parts: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for i in &v.pads[net] {
            let r = v.part(*i);
            if b.pads[*i].kind.starts_with("power_in") && !v.passes_on(*i) && s.on("decap", &[r, name]) { parts.entry(r).or_default().push(*i) }
        }
        if parts.is_empty() { continue }
        let here = caps.get(&net).cloned().unwrap_or_default();
        let off = |r: &str| format!("If this is intended, `auto off decap {r}` in the board's .kicad_formal file ends the warning");
        if here.is_empty() {
            for (r, pins) in &parts {
                out.checked.pins += pins.len();
                let p = &b.pads[pins[0]];
                out.findings.push(warn("decoupling", format!("{r}: no decoupling capacitor on {}", leaf(name)), format!("{} takes its supply from {name}, and no capacitor on the board joins that net to ground.", p.name),
                    vec![Anchor { reference: r.to_string(), pin: p.name.clone(), net: name.clone(), ..anchor(format!("{r} supply {name}"), p.centre) }], format!("Add a capacitor from {} to ground next to {}. {}", leaf(name), p.name, off(r))));
            }
            continue
        }
        let Some(g) = v.graph(net) else { continue };
        let node = |i: usize| g.pad_node.get(&b.pads[i].pad).copied();
        let d = reach(&g, &here.iter().filter_map(|i| node(*i)).collect::<Vec<_>>());
        for (r, pins) in &parts {
            // a pin no copper joins to a capacitor is not routed yet: DRC says so
            let at: Vec<(Z, usize)> = pins.iter().filter_map(|i| Some((d[node(*i)?]?, *i))).collect();
            if at.len() < pins.len() { v.skipped.push(format!("{r} on {}: not routed to a capacitor", leaf(name))) }
            out.checked.pins += at.len();
            let mut long: Vec<(Z, usize)> = at.into_iter().filter(|a| a.0 > s.decap).collect();
            long.sort_by_key(|a| (-a.0, a.1));
            let Some((dist, worst)) = long.first().copied() else { continue };
            let from = reach(&g, &node(worst).into_iter().collect::<Vec<_>>());
            let near = here.iter().filter_map(|i| Some((from[node(*i)?]?, v.part(*i)))).min().map_or("", |c| c.1);
            let p = &b.pads[worst];
            let more: Vec<String> = long[1..].iter().map(|(d, i)| format!("{} ({})", b.pads[*i].name, len(*d))).collect();
            out.findings.push(warn("decoupling", format!("{r}: decoupling capacitor far from its {} pin", leaf(name)),
                format!("The nearest capacitor to ground for {} on {name} is {near}, {} away along the copper; the limit is {}.{}", p.name, len(dist), len(s.decap), if more.is_empty() { String::new() } else { format!(" Also too far: {}.", some(&more, 6)) }),
                vec![Anchor { reference: r.to_string(), pin: p.name.clone(), net: name.clone(), ..anchor(format!("{r} supply {name}"), p.centre) }],
                format!("Move a capacitor next to {}, or add one there. {}", p.name, off(r))));
        }
    }
}

/// A stretch of track with no plane next to it.
struct Bare { len: Z, at: Pt, layer: usize }
/// The stretches of a net with no plane on a neighbouring layer, and where it runs from over one net's plane to over another's.
fn bare(v: &View, net: usize) -> (Vec<Bare>, Vec<(Pt, usize, usize, usize)>) {
    let b = v.b;
    let vias: Vec<(Pt, Z)> = b.model.board.vias.iter().filter(|x| x.net == net).map(|x| (x.c, x.dia / 2 + OPENING)).collect();
    let pads: Vec<Rect> = v.pads[net].iter().map(|i| b.model.board.pads[b.pads[*i].pad].r).map(|r| Rect::new(r.x0 - OPENING, r.y0 - OPENING, r.x1 + OPENING, r.y1 + OPENING)).collect();
    let (mut out, mut splits) = (vec![], vec![]);
    for t in b.raw_tracks.iter().filter(|t| t.net == net) {
        let near: Vec<&(Rect, &Fill)> = [t.layer.checked_sub(1), Some(t.layer + 1)].into_iter().flatten().filter_map(|l| v.planes.get(l)).flatten().collect();
        let l = isqrt(dist2(t.a, t.b)).unwrap_or(0);
        let n = l / STEP + 1;
        // a stretch in half steps: a point stands for the half step on either side of it, an end for one
        let (mut run, mut from, mut over): (Z, Pt, Option<BTreeSet<usize>>) = (0, t.a, None);
        for k in 0..=n {
            let p = Pt { x: t.a.x + (t.b.x - t.a.x) * k / n, y: t.a.y + (t.b.y - t.a.y) * k / n };
            let open = vias.iter().any(|(c, r)| dist2(*c, p) <= r * r) || pads.iter().any(|r| r.has(p));
            let nets: BTreeSet<usize> = near.iter().filter(|(r, f)| r.has(p) && inside_eo(&f.poly, p)).map(|(_, f)| f.net).collect();
            if nets.is_empty() && !open { if run == 0 { from = p } run += if k == 0 || k == n { 1 } else { 2 } }
            if (!nets.is_empty() || open || k == n) && run > 0 { out.push(Bare { len: run * l / (2 * n), at: Pt { x: (from.x + p.x) / 2, y: (from.y + p.y) / 2 }, layer: t.layer }); run = 0 }
            if !nets.is_empty() {
                if let Some(was) = &over { if was.is_disjoint(&nets) { splits.push((p, t.layer, *was.first().unwrap(), *nets.first().unwrap())) } }
                over = Some(nets);
            }
        }
    }
    (out, splits)
}

fn return_path(v: &View, s: &Settings, pair: &Pair, out: &mut Report) {
    let b = v.b;
    let (mut worst, mut splits): (Option<(Z, usize, Bare)>, Vec<(Pt, usize, usize, usize)>) = (None, vec![]);
    for net in [pair.p, pair.n] {
        let (runs, cross) = bare(v, net);
        splits.extend(cross);
        let total: Z = runs.iter().map(|r| r.len).sum();
        let Some(longest) = runs.into_iter().max_by_key(|r| r.len) else { continue };
        if total > s.ret && worst.as_ref().is_none_or(|w| total > w.0) { worst = Some((total, net, longest)) }
    }
    let fix = format!("Route the pair over an unbroken ground plane, or close the gap in the plane under it. If the signal is slow enough not to matter, `auto off return {}` in the board's .kicad_formal file ends the warning", leaf(&b.nets[pair.p]));
    let split = splits.first().map(|(p, layer, x, y)| (*p, *layer, format!("on {} near {} it passes from over {} to over {}", b.layers[*layer], place(*p), b.nets[*x], b.nets[*y])));
    if let Some((total, net, at)) = worst {
        out.findings.push(warn("return-path", format!("{}: no plane under part of the pair", pair.name),
            format!("{} runs {} with no ground or supply plane on the layer next to it; the longest stretch is on {} near {}. Its return current has to go another way round, which radiates and spoils the impedance.{}", b.nets[net], len(total), b.layers[at.layer], place(at.at), split.map_or(String::new(), |s| format!(" Also, {}.", s.2))),
            vec![Anchor { net: b.nets[net].clone(), layer: b.layers[at.layer].clone(), ..anchor(format!("pair {} plane", b.nets[pair.p]), at.at) }], fix.clone()));
    } else if let Some((p, layer, what)) = split {
        out.findings.push(warn("return-path", format!("{}: the pair crosses a split in its plane", pair.name),
            format!("The pair has no plane that runs on under it: {what}. Its return current has to go round the gap."),
            vec![Anchor { net: b.nets[pair.p].clone(), layer: b.layers[layer].clone(), ..anchor(format!("pair {} plane", b.nets[pair.p]), p) }], fix));
    }
}

fn stitch(v: &View, s: &Settings, pair: &Pair, out: &mut Report) {
    let b = v.b;
    let bd = &b.model.board;
    let ground = |l: usize| -> Vec<usize> { [l.checked_sub(1), Some(l + 1)].into_iter().flatten().filter(|k| v.planes.get(*k).is_some_and(|p| p.iter().any(|(_, f)| v.ground[f.net]))).collect() };
    let near = |c: Pt| bd.vias.iter().any(|g| v.ground[g.net] && dist2(g.c, c) <= s.stitch * s.stitch) || bd.pads.iter().any(|p| v.ground[p.net] && p.l0 < p.l1 && dist2(Pt { x: (p.r.x0 + p.r.x1) / 2, y: (p.r.y0 + p.r.y1) / 2 }, c) <= s.stitch * s.stitch);
    let mut alone: Vec<(Pt, usize)> = vec![];
    for x in bd.vias.iter().filter(|x| x.net == pair.p || x.net == pair.n) {
        let on: BTreeSet<usize> = b.raw_tracks.iter().filter(|t: &&Track| t.net == x.net && x.l0 <= t.layer && t.layer <= x.l1 && [t.a, t.b].iter().any(|e| dist2(*e, x.c) <= (x.dia / 2) * (x.dia / 2))).map(|t| t.layer).collect();
        let (Some(l0), Some(l1)) = (on.first(), on.last()) else { continue };
        let (g0, g1) = (ground(*l0), ground(*l1));
        // the same plane on both sides of the via carries the return current on; no ground plane at all is `return_path`'s to say
        if l0 == l1 || g0.is_empty() || g1.is_empty() || g0.iter().any(|g| g1.contains(g)) { continue }
        if !near(x.c) { alone.push((x.c, x.net)) }
    }
    let Some((at, net)) = alone.first().copied() else { return };
    out.findings.push(warn("stitching", format!("{}: no ground via where the pair changes layer", pair.name),
        format!("{} no ground via or through pad within {}: {}. The return current changes plane there too, and needs its own way down.", if alone.len() == 1 { "A via of the pair has".into() } else { format!("{} vias of the pair have", alone.len()) }, len(s.stitch), some(&alone.iter().map(|a| place(a.0)).collect::<Vec<_>>(), 4)),
        vec![Anchor { net: b.nets[net].clone(), ..anchor(format!("pair {} vias", b.nets[pair.p]), at) }],
        "Put a ground via beside each via of the pair, joining the ground planes of both layers".into()));
}

fn skew(v: &mut View, s: &Settings, pair: &Pair, out: &mut Report) {
    let b = v.b;
    let (Some(gp), Some(gn)) = (v.graph(pair.p), v.graph(pair.n)) else { return };
    let on = |net: usize| { let mut m: BTreeMap<usize, Vec<usize>> = BTreeMap::new(); for i in &v.pads[net] { m.entry(b.pads[*i].part).or_default().push(*i) } m };
    let (pp, pn) = (on(pair.p), on(pair.n));
    // the parts on both sides; the two farthest apart along the copper are the pair's ends
    let both: Vec<usize> = pp.keys().filter(|k| pn.contains_key(k)).copied().collect();
    let dist = |g: &NetGraph, m: &BTreeMap<usize, Vec<usize>>, a: usize| -> BTreeMap<usize, Z> {
        let nodes = |k: usize| m[&k].iter().filter_map(|i| g.pad_node.get(&b.pads[*i].pad).copied()).collect::<Vec<_>>();
        let d = reach(g, &nodes(a));
        both.iter().filter(|k| **k != a).filter_map(|k| Some((*k, nodes(*k).iter().filter_map(|n| d[*n]).min()?))).collect()
    };
    let mut ends: Option<(Z, Z, usize, usize)> = None;
    for a in &both {
        let (dp, dn) = (dist(&gp, &pp, *a), dist(&gn, &pn, *a));
        for (k, lp) in &dp { if let Some(ln) = dn.get(k) { if a < k && ends.is_none_or(|e| lp + ln > e.0 + e.1) { ends = Some((*lp, *ln, *a, *k)) } } }
    }
    let Some((lp, ln, x, y)) = ends else { return };
    if (lp - ln).abs() <= s.skew { return }
    let at = b.pads[pp[&x][0]].centre;
    out.findings.push(warn("skew", format!("{}: the two sides differ in length", pair.name),
        format!("From {} to {}, {} is {} and {} is {}: {} apart, the limit is {}.", b.refs[x], b.refs[y], leaf(&b.nets[pair.p]), len(lp), leaf(&b.nets[pair.n]), len(ln), len((lp - ln).abs()), len(s.skew)),
        vec![Anchor { reference: b.refs[x].clone(), net: b.nets[pair.p].clone(), ..anchor(format!("pair {} length", b.nets[pair.p]), at) }],
        "Lengthen the shorter side near the end where the two part, or set the interface's own limit with `limit skew MM` in the board's .kicad_formal file".into()));
}

/// The declared loads of each net, all drawn at once: one flow from the net's sources to every load.
fn supply(v: &mut View, s: &Settings, out: &mut Report, errs: &mut Vec<String>) {
    let b = v.b;
    let mut nets: BTreeMap<usize, Vec<(&str, Z)>> = BTreeMap::new();
    for (r, n, ma) in &s.loads {
        let Some(net) = v.net(n) else { errs.push(format!("load {r}: no net {n}")); continue };
        if !v.pads[net].iter().any(|i| v.part(*i) == r) { errs.push(format!("load {r}: no pad of it is on {n}")); continue }
        nets.entry(net).or_default().push((r, *ma));
    }
    let mut fed: HashMap<usize, Vec<usize>> = HashMap::new();
    for (n, p) in &s.sources {
        let Some(net) = v.net(n) else { errs.push(format!("source {n}: no such net")); continue };
        match v.pads[net].iter().filter(|i| b.pads[**i].name == *p).copied().collect::<Vec<_>>() { q if q.is_empty() => errs.push(format!("source {n}: no pad {p} on it")), q => fed.entry(net).or_default().extend(q) }
    }
    for (net, loads) in nets {
        let name = &b.nets[net];
        if !s.on("supply", &[name]) { continue }
        let src = fed.remove(&net).unwrap_or_else(|| v.pads[net].iter().filter(|i| b.pads[**i].kind.starts_with("power_out")).copied().collect());
        if src.is_empty() { errs.push(format!("load on {}: nothing on the net is a power output; say where it is fed with `source {} REF.PAD`", leaf(name), leaf(name))); continue }
        let Some(g) = v.graph(net) else { continue };
        let node = |i: &usize| g.pad_node.get(&b.pads[*i].pad).copied();
        // nodes past the copper's: the feed, the draw, then one for each load
        let (feed, draw) = (g.n, g.n + 1);
        let mut es: Vec<(usize, usize, Z)> = g.edges.iter().map(|e| (e.0, e.1, e.2)).collect();
        es.extend(src.iter().filter_map(node).map(|n| (feed, n, JOIN_MA)));
        for (k, (r, _)) in loads.iter().enumerate() { es.extend(v.pads[net].iter().filter(|i| v.part(**i) == *r).filter_map(node).map(|n| (n, g.n + 2 + k, JOIN_MA))) }
        let total = g.n + 2 + loads.len();
        let Some(label) = components(total, &es.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>()) else { continue };
        let mut req = 0;
        for (k, (r, ma)) in loads.iter().enumerate() {
            if label[g.n + 2 + k] == label[feed] { es.push((g.n + 2 + k, draw, *ma)); req += ma } else { v.skipped.push(format!("{r} on {}: not routed to its supply", leaf(name))) }
        }
        if req == 0 { continue }
        out.checked.supplies += 1;
        let r = pdn_analyse(&PdnSpec { id: 0, n: total, edges: es, src: feed, dst: draw, req });
        if r.ok { continue }
        // the narrowest copper: what the certified cut goes through
        let side = |n: usize| r.cut_side.get(n).copied().unwrap_or(false);
        let mut necks: Vec<(Z, Pt)> = g.edges.iter().filter(|e| side(e.0) != side(e.1)).map(|e| (e.2, Pt { x: (g.at[e.0].x + g.at[e.1].x) / 2, y: (g.at[e.0].y + g.at[e.1].y) / 2 })).collect();
        necks.sort_by_key(|n| (n.0, n.1.x, n.1.y));
        necks.dedup();
        let at = necks.first().map_or(b.pads[src[0]].centre, |n| n.1);
        out.findings.push(warn("supply-copper", format!("{}: copper too narrow for its load", leaf(name)),
            format!("{} draw {req} mA; the copper from {} carries {} mA at a 10 °C rise. The narrowest place: {}.", loads.iter().map(|(r, ma)| format!("{r} {ma} mA")).collect::<Vec<_>>().join(", "), some(&src.iter().map(|i| b.pads[*i].name.clone()).collect::<Vec<_>>(), 3), r.value, some(&necks.iter().map(|(ma, p)| format!("{ma} mA at {}", place(*p))).collect::<Vec<_>>(), 4)),
            vec![Anchor { net: name.clone(), ..anchor(format!("supply {name}"), at) }],
            "Widen the track, add vias in parallel, or carry the supply on a filled zone there".into()));
    }
}

/// A board checked against what it says about itself and `text`, its rules file ("" without one).
pub fn check(b: &Pcb, text: &str) -> Report {
    let (s, mut errs) = Settings::read(text);
    let mut out = Report::default();
    if s.off.iter().any(|(k, _)| k.is_empty()) { return out }
    let mut v = View::new(b);
    // a zone with no copper in the file: every check through a plane would be of a board that is not there
    let poured = !b.model.board.fills.is_empty() || b.unfilled == 0;
    if poured {
        decap(&mut v, &s, &mut out);
        for pair in v.pairs() {
            let names = [b.nets[pair.p].as_str(), b.nets[pair.n].as_str()];
            out.checked.pairs += 1;
            if s.on("return", &names) { return_path(&v, &s, &pair, &mut out) }
            if s.on("stitch", &names) { stitch(&v, &s, &pair, &mut out) }
            if s.on("skew", &names) { skew(&mut v, &s, &pair, &mut out) }
        }
        supply(&mut v, &s, &mut out, &mut errs);
    } else { v.skipped.push("the zones are not filled: fill them in KiCad (B) and save".into()) }
    let told = |rule: &str, sev: &str, title: &str, detail: String, fix: &str| Finding { source: SOURCE.into(), severity: sev.into(), rule: rule.into(), title: title.into(), detail, fix: fix.into(), ..Default::default() };
    if poured && s.loads.is_empty() {
        // a supply made on this board, feeding parts: its copper can be checked once the currents are known
        let made: Vec<String> = (1..b.nets.len()).filter(|n| v.supply[*n] && s.on("supply", &[&b.nets[*n]]))
            .filter(|n| { let has = |k: &str| v.pads[*n].iter().any(|i| b.pads[*i].kind.starts_with(k) && !v.passes_on(*i)); has("power_out") && has("power_in") }).map(|n| leaf(&b.nets[n]).to_string()).collect();
        if !made.is_empty() { out.findings.push(told("supply-currents", "info", "Supply copper is not checked: no currents given", format!("Supplies made on this board: {}. With the current each part draws, their tracks and vias are checked against it.", some(&made, 8)),
            "Add a line `load REF NET MA` for each part that draws from a supply, with its maximum supply current from the datasheet, to the .kicad_formal file beside the board (same name as the .kicad_pcb). `auto off supply` ends this note")) }
    }
    if !errs.is_empty() { out.findings.push(told("rules", "warning", "Lines of the .kicad_formal file are not used", errs.join("; "), "Correct the lines: `load REF NET MA`, `source NET REF.PAD`, `limit decap|return|stitch|skew MM`, `auto off CHECK NAME`")) }
    v.skipped.sort(); v.skipped.dedup();
    if !v.skipped.is_empty() { out.findings.push(told("not-checked", "info", "Not everything could be checked", format!("{}.", some(&v.skipped, 8)), "")) }
    out
}
