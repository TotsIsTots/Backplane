//! Board checks nobody has to write rules for (docs/board-checks.md). The other checks of this module wait for a rules file that
//! names pads and layers; these read what to check off the board: its supply pins (the pin types KiCad writes on the pads), its
//! capacitors to ground and its differential pairs (net names), afresh at every run, so they never go stale as the board is edited.
//!
//!  - `decap`: every supply pin has a capacitor to ground near it, measured along the net's copper;
//!  - `return`: a differential pair, a clock or a `noisy` net runs over an unbroken plane, on the layer next to it;
//!  - `stitch`: where such a signal changes plane with a via, a ground via is near;
//!  - `edge`: it does not run along the board's edge; `loop`: a converter's switching current has a short loop, over ground (`emc.rs`);
//!  - `skew`: the two sides of a pair are about as long, between the same two parts;
//!  - `supply`: what the currents of a supply do in its copper (`supply.rs`): how much voltage each part is left with (`drop`) and how
//!    warm the tracks and vias run (`heat`). Only for the currents a person or an agent declares: a board file does not say them.
//!
//!  - `impedance`: a pair (or a net a person names) has the impedance its interface wants, worked out from the copper and the stackup
//!    (`impedance.rs`);
//!  - `stackup`: the board file's stackup is one its fab makes; if not, what the checks of the copper find with the fab's (`made.rs`);
//!  - `tolerance`: the impedances and the supplies again as the fab's tolerances may make them (`spread.rs`);
//!  - `crosstalk`: what switching nodes and clocks put on feedback, crystal and analog tracks beside or under them (`crosstalk.rs`).
//!
//! Distances are exact over the copper graph of `extract::net_graph` (`graph::sssp`), whose ways through a plane are straight lines:
//! a distance reported as too long is at least that long. The limits are defaults, and which nets are pairs or supplies is read from
//! names and pin types, so a finding is a warning. What could not be checked is said, never passed over.
use super::extract::{mm, net_graph, nm, Clock, NetGraph, Pcb};
use super::geom::{dist2, Pt, Rect};
use super::graph::sssp;
use super::impedance::{self, away, Cut, Stack};
use super::made::{Fab, Made};
use super::interval::isqrt;
use super::pcb::{Fill, Track};
use super::polygon::inside_eo;
use super::spread::{self, Left, Range, Tol};
use super::supply::{ampacity, Copper, Hot, Solved};
use super::super::findings::{Anchor, Finding};
use super::Z;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The findings source of these checks, and its name in the list.
pub const SOURCE: &str = "layout";
pub const LABEL: &str = "Board checks";
/// The first words of the lines of a `.kicad_formal` file that are for these checks:
/// ```text
/// load REF NET MA                  the part draws this current from this net (all its pins on the net together)
/// source NET PAD [GROUND_PAD]      where the net is fed, and where its current goes back to ground (default: see `feed`, `back`)
/// voltage NET VOLTS                the net's voltage, when its name does not say it (+3V3 does)
/// impedance NET OHMS               what the net wants: across the pair for one side of a pair, else to the planes
/// noisy NET [VOLTS]                it switches this far, and fast; quiet NET: it is easily disturbed (default: see `crosstalk.rs`)
/// limit decap|return|stitch|edge|loop|skew MM
/// limit crosstalk MV               the most a quiet net may be moved
/// limit impedance PERCENT          of what is wanted, either way
/// limit drop PERCENT               of the supply's voltage
/// limit heat DEGREES
/// tolerance track|laminate|er PERCENT  how far the boards made may be off (default: the fab's, `spread.rs`)
/// auto off [CHECK [NAME]]          no such check (all of them, one, or one for a part or a net)
/// ```
pub const WORDS: [&str; 9] = ["load", "source", "voltage", "impedance", "noisy", "quiet", "limit", "tolerance", "auto"];
/// Whether a rules file asks for a proved check: a line that is not one of these settings.
pub fn has_rules(text: &str) -> bool { text.lines().filter_map(|l| l.split('#').next()?.split_whitespace().next()).any(|w| !WORDS.contains(&w)) }
const CHECKS: [&str; 13] = ["stackup", "tolerance", "decap", "return", "stitch", "edge", "loop", "skew", "impedance", "crosstalk", "supply", "drop", "heat"];

const MM: Z = 1_000_000;
/// How far along a net the return path is looked at: finer than any gap between two planes a fabricator makes.
const STEP: Z = 100_000;
/// Copper this near a via or pad of the net itself is not held to the return path: the plane has to open there.
const OPENING: Z = 500_000;
/// Nets larger than this are not walked (the copper graph of a plane joins everything on it pairwise).
const MAX_NODES: usize = 2500;
const MAX_EDGES: usize = 600_000;
/// The most a line may declare: 1000 A, 1000 V.
const MOST: Z = 1_000_000;
/// The voltage a supply of unknown voltage may lose (V).
const LOST: f64 = 0.1;
/// How much of a pair may miss its impedance (mm): the fan-out at the parts, short against the edges of the signals looked at.
const SHORT: f64 = 10.0;
/// How far apart along a track the cuts across it are (mm), and the most different ones to work out for a board.
const EVERY: f64 = 0.5;
const MOST_CUTS: usize = 1500;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings { pub decap: Z, pub ret: Z, pub stitch: Z, pub skew: Z, /* beside the board's edge; a converter's loop */ pub edge: Z, pub hot: Z, /* millionths of a percent, of a degree */ pub drop: Z, pub heat: Z, pub ohms: Z, pub wanted: Vec<(String, Z)>, pub noise: Z, pub noisy: Vec<(String, Option<Z>)>, pub quiet: Vec<String>, pub volts: Vec<(String, Z)>, pub loads: Vec<(String, String, Z)>, /* net, pad it comes in at, pad it goes back to ground at */ pub sources: Vec<(String, String, Option<String>)>, pub tol: Tol, pub off: Vec<(String, String)> }
impl Default for Settings {
    /// 10 mm from pin to capacitor; 3 mm without a plane; a ground via within 3 mm; 3.8 mm between the sides of a pair (USB 2.0's 150 mil);
    /// 10 mm of a fast track along the board's edge, a fifteenth of a wave of 1 GHz; 10 mm from pad to pad round a converter's loop, between the
    /// two worse placements of TI's SNVA638A (`emc.rs`);
    /// 3 % of a supply's voltage lost on the way; copper 20 °C warmer than the board round it;
    /// an impedance 15 % off (USB 2.0's and HDMI's own tolerance); 0.1 V put on a sensitive net, an eighth of a regulator's usual reference.
    fn default() -> Self { Settings { decap: 10 * MM, ret: 3 * MM, stitch: 3 * MM, skew: 3_800_000, edge: 10 * MM, hot: 10 * MM, drop: 3 * MM, heat: 20 * MM, ohms: 15 * MM, wanted: vec![], noise: 100 * MM, noisy: vec![], quiet: vec![], volts: vec![], loads: vec![], sources: vec![], tol: Tol::default(), off: vec![] } }
}
impl Settings {
    /// These checks' lines of a rules file, and what is wrong with them.
    pub fn read(text: &str) -> (Settings, Vec<String>) {
        let (mut s, mut errs) = (Settings::default(), vec![]);
        for (i, line) in text.lines().enumerate() {
            let t: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
            let len = |v: &str| nm(v).filter(|v| *v > 0);
            match t.as_slice() {
                ["load", r, n, ma] => match ma.parse::<Z>() { Ok(ma) if ma > 0 && ma < MOST => s.loads.push((r.to_string(), n.to_string(), ma)), _ => errs.push(format!("line {}: load: {ma} is not a current in whole mA", i + 1)) },
                ["source", n, p, g @ ..] if g.len() < 2 => s.sources.push((n.to_string(), p.to_string(), g.first().map(|g| g.to_string()))),
                ["voltage", n, v] => match len(v.trim_end_matches(['V', 'v'])) { Some(v) if v < 1000 * MM => s.volts.push((n.to_string(), v)), _ => errs.push(format!("line {}: voltage: {v} is not a voltage", i + 1)) },
                ["quiet", n] => s.quiet.push(n.to_string()),
                ["noisy", n] => s.noisy.push((n.to_string(), None)),
                ["noisy", n, v] => match len(v.trim_end_matches(['V', 'v'])) { Some(v) if v < 1000 * MM => s.noisy.push((n.to_string(), Some(v))), _ => errs.push(format!("line {}: noisy: {v} is not a voltage", i + 1)) },
                ["impedance", n, z] => match len(z) { Some(z) if (10 * MM..=300 * MM).contains(&z) => s.wanted.push((n.to_string(), z)), _ => errs.push(format!("line {}: impedance: {z} is not one from 10 to 300 ohms", i + 1)) },
                ["limit", k, v] => match (*k, len(v)) {
                    ("decap", Some(v)) => s.decap = v, ("return", Some(v)) => s.ret = v, ("stitch", Some(v)) => s.stitch = v, ("skew", Some(v)) => s.skew = v, ("edge", Some(v)) => s.edge = v, ("loop", Some(v)) => s.hot = v,
                    ("drop", Some(v)) => s.drop = v, ("heat", Some(v)) => s.heat = v, ("impedance", Some(v)) => s.ohms = v, ("crosstalk", Some(v)) => s.noise = v,
                    (_, None) => errs.push(format!("line {}: limit: {v} is not a number over 0", i + 1)),
                    _ => errs.push(format!("line {}: limit: no check {k}", i + 1)),
                },
                ["tolerance", k, v] => match (*k, len(v).map(|v| f(v) / 100.0).filter(|v| *v < 0.5)) {
                    ("track", Some(v)) => s.tol.track = Some(v), ("laminate", Some(v)) => s.tol.laminate = v, ("er", Some(v)) => s.tol.er = v,
                    (_, None) => errs.push(format!("line {}: tolerance: {v} is not a percentage under 50", i + 1)),
                    _ => errs.push(format!("line {}: tolerance: no {k}, only track, laminate and er", i + 1)),
                },
                ["auto", "off"] => s.off.push((String::new(), String::new())),
                ["auto", "off", k, r @ ..] if CHECKS.contains(k) && r.len() < 2 => s.off.push((k.to_string(), r.first().unwrap_or(&"").to_string())),
                [k, ..] if WORDS.contains(k) => errs.push(format!("line {}: {} is not understood", i + 1, t.join(" "))),
                _ => {}
            }
        }
        (s, errs)
    }
    pub(super) fn on(&self, check: &str, names: &[&str]) -> bool { !self.off.iter().any(|(k, n)| (k.is_empty() || k == check) && (n.is_empty() || names.contains(&n.as_str()))) }
}

/// What was looked at, so an empty list can be told from nothing to check.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked { pub pins: usize, pub pairs: usize, /* clocks and other fast nets by themselves; converters' loops */ pub fast: usize, pub loops: usize, pub supplies: usize, /* nets and pairs whose impedance was worked out */ pub lines: usize, /* sensitive nets looked at for crosstalk */ pub quiet: usize }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit { Ohms, /* volts lost before a part */ Lost, /* volts a net is moved by another */ Moved }
/// One thing worked out from the copper, to be held against the same of another build of the board.
#[derive(Clone, Debug)]
pub struct Figure { pub unit: Unit, pub name: String, pub value: f64, pub want: Option<f64>, /* what it is likely to come out at on the boards made */ pub spread: Option<(f64, f64)> }
impl Figure {
    pub fn amount(&self) -> String { if self.unit == Unit::Ohms { ohms(self.value) } else { volts(self.value) } }
    pub fn text(&self) -> String { format!("{} {}{}", self.name, self.amount(), if self.unit == Unit::Lost { " lost" } else { "" }) }
}
#[derive(Clone, Debug, Default)]
pub struct Report { pub findings: Vec<Finding>, pub checked: Checked, pub figures: Vec<Figure> }
impl Report {
    /// Nothing on the board is of these checks' concern: they need no place in the list.
    pub fn idle(&self) -> bool { self.findings.is_empty() && self.checked == Checked::default() }
}

// Names ----------------------------------------------------------------------------------------------------------------------------

/// A net's own name, without its sheet: "/Power/+3V3" is "+3V3".
pub(super) fn leaf(net: &str) -> &str { net.rsplit('/').next().filter(|l| !l.is_empty()).unwrap_or(net) }
/// A net's name as KiCad shows it: its files write a slash inside a name as "{slash}".
pub(super) fn plain(net: &str) -> String { net.replace("{slash}", "/") }
/// Whether a person means `net` by `name`: whole or without its sheet, a slash inside it written either way.
fn called(net: &str, name: &str) -> bool { net == name || leaf(net) == name || net.contains("{slash}") && (plain(net) == name || plain(leaf(net)) == name) }
/// A pair's name, what its two sides share said once: "USB_D+/-", "CLK_P/N"; "TXP_1 / TXN_1" when they differ in the middle.
pub(super) fn both(p: &str, n: &str) -> String {
    let same: usize = p.chars().zip(n.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    if same > 0 && p.len() - same <= 1 && n.len() - same <= 1 { format!("{p}/{}", &n[same..]) } else { format!("{p} / {n}") }
}
pub fn is_ground(net: &str) -> bool { let n = leaf(net).to_ascii_uppercase(); n.contains("GND") || n.starts_with("VSS") || n == "0V" }
/// A supply by its name ("+3V3", "VCC", "VBUS"), for a board whose pads carry no pin types.
pub(super) fn supply_name(net: &str) -> bool {
    let n = leaf(net).to_ascii_uppercase();
    // (what measures, watches or switches a supply is a signal: "VBAT_ADC", "+5V_EN")
    if super::crosstalk::words(&n).iter().skip(1).any(|w| matches!(w.as_str(), "ADC" | "AIN" | "SENSE" | "SNS" | "MON" | "MEAS" | "DET" | "DETECT" | "EN" | "ENABLE" | "PG" | "PGOOD" | "OK" | "FB" | "DIV" | "SEL" | "CTRL" | "GATE" | "FAULT" | "FLT" | "VALID")) { return false }
    n.strip_prefix('+').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) || ["VCC", "VDD", "VBUS", "VBAT", "VSYS"].iter().any(|p| n.starts_with(p))
}
/// The voltage a net's name says: "+3V3" 3.3, "+5V" 5, "VDD_1V8" 1.8, "+3.3V" 3.3 (None: "VCC").
pub fn named_volts(net: &str) -> Option<f64> {
    let n = leaf(net).as_bytes();
    let digits = |mut i: usize| { let s = i; while i < n.len() && n[i].is_ascii_digit() { i += 1 } (s, i) };
    let mut i = 0;
    while i < n.len() {
        if !n[i].is_ascii_digit() { i += 1; continue }
        let (a, b) = digits(i);
        let whole = std::str::from_utf8(&n[a..b]).ok()?;
        let (part, end) = if b < n.len() && n[b] == b'.' { let (c, d) = digits(b + 1); (std::str::from_utf8(&n[c..d]).ok()?, d) } else { ("", b) };
        if end < n.len() && n[end].eq_ignore_ascii_case(&b'V') {
            let (c, d) = digits(end + 1);
            let part = if part.is_empty() { std::str::from_utf8(&n[c..d]).ok()? } else { part };
            // (a letter right after is a word of its own: "5Vin")
            return format!("{whole}.{part}0").parse().ok().filter(|v| *v > 0.0 && *v < 1000.0)
        }
        i = end.max(b);
    }
    None
}
pub(super) fn letters(r: &str) -> &str {
    let r = r.trim_end_matches(|c: char| c.is_ascii_digit());
    // "Cin1", "Rfbt": what the part is for comes after its letter; "Conn", "Coil", "Relay" are words
    let word = ["Con", "Coi", "Cry", "Rel", "Reg", "Led", "Lamp"].iter().any(|w| r.starts_with(w));
    match r.char_indices().nth(1) { Some((1, c)) if c.is_ascii_lowercase() && !word && r.starts_with(['C', 'R', 'L', 'D', 'Q', 'U']) => &r[..1], _ => r }
}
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

/// The differential impedance a pair's interface wants, by the names of its nets: USB 90 Ω, PCI Express 85, HDMI, Ethernet, LVDS, MIPI
/// and DisplayPort 100. None: the name does not say.
pub fn wanted(net: &str) -> Option<f64> { by_name(leaf(net)).or_else(|| by_name(net)) }
/// (The net's own name first: a sheet called "USB-Ethernet" has both on it.)
fn by_name(net: &str) -> Option<f64> {
    let n = net.to_ascii_uppercase();
    let has = |l: &[&str]| l.iter().any(|k| n.contains(k));
    let own = leaf(&n).trim_end_matches(')');
    let own = own.trim_end_matches(['+', '-']).trim_end_matches("_P").trim_end_matches("_N");
    // the last word: "Net-(J1-D+)" is D, "/U1D+" is U1D
    let word = own.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
    if has(&["PCIE", "PERP", "PERN", "PETP", "PETN"]) { return Some(85.0) }
    if has(&["TMDS", "HDMI", "LVDS", "MDI", "MIPI", "CSI", "DSI", "ETH", "SGMII", "DISPLAYPORT", "SATA"]) { return Some(100.0) }
    if has(&["USB", "SSTX", "SSRX"]) || word == "D" || matches!(word, "DP" | "DM" | "DN") || word.strip_suffix('D').is_some_and(|r| r.ends_with(|c: char| c.is_ascii_digit())) { return Some(90.0) }
    matches!(letters(word), "TD" | "RD" | "TRD").then_some(100.0)
}

// The board's parts -----------------------------------------------------------------------------------------------------------------

struct Pair { p: usize, n: usize, name: String }
/// A fast signal whose way back matters: a pair, or a net by itself (a clock, or one a person calls noisy).
pub(super) struct Route { pub nets: Vec<usize>, pub name: String, /* a converter's switch node */ pub switch: bool }
impl Route {
    fn of(x: &Pair) -> Route { Route { nets: vec![x.p, x.n], name: x.name.clone(), switch: false } }
    pub fn pair(&self) -> bool { self.nets.len() > 1 }
    pub fn who(&self) -> &'static str { if self.pair() { "pair" } else { "track" } }
}

/// What the checks share about a board.
pub(super) struct View<'a> {
    pub b: &'a Pcb,
    pub ground: Vec<bool>,
    pub supply: Vec<bool>,
    /// pads (indices in `b.pads`) of each net
    pub pads: Vec<Vec<usize>>,
    /// ground and supply fills of each layer, with their boxes
    pub planes: Vec<Vec<(Rect, &'a Fill)>>,
    /// how much copper the supplies are given
    left: Left,
    /// which footprints are chips
    chips: Vec<bool>,
    /// which take a supply through a pin
    fed: Vec<bool>,
    /// parts left out of a check, and why
    pub skipped: Vec<String>,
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
        // a converter's switch pin may be typed as a supply's: the side of its coil that switches is none
        for (n, s) in supply.iter_mut().enumerate().filter(|(n, s)| **s && !supply_name(&b.nets[*n])) {
            let on = |ok: &dyn Fn(&super::extract::PadRef) -> bool| pads[n].iter().any(|i: &usize| ok(&b.pads[*i]));
            if on(&|p| letters(&b.refs[p.part]) == "L") && on(&|p| super::crosstalk::only_switch(&p.what)) { *s = false }
        }
        // a chip by its reference, or by its supply pins when it is called something else
        let mut fed = vec![false; b.refs.len()];
        for p in &b.pads { if p.kind.starts_with("power_") { fed[p.part] = true } }
        let chips = b.refs.iter().zip(&b.libs).zip(&fed).map(|((r, lib), fed)| match letters(r).to_ascii_uppercase().as_str() {
            "U" | "IC" | "PS" | "VR" | "REG" => true,
            "R" | "C" | "L" | "D" | "Q" | "J" | "P" | "CN" | "CON" | "CONN" | "TP" | "JP" | "H" | "BT" | "SW" | "F" | "FB" | "MH" | "BUS" | "K" | "S" | "LED" | "" => false,
            _ => *fed && !lib.starts_with("Connector"),
        }).collect();
        let mut planes = vec![vec![]; b.layers.len()];
        for f in b.model.board.fills.iter().filter(|f| ground[f.net] || supply[f.net]) {
            let (Some(x0), Some(x1), Some(y0), Some(y1)) = (f.poly.iter().map(|p| p.x).min(), f.poly.iter().map(|p| p.x).max(), f.poly.iter().map(|p| p.y).min(), f.poly.iter().map(|p| p.y).max()) else { continue };
            planes[f.layer].push((Rect::new(x0, y0, x1, y1), f));
        }
        View { b, ground, supply, pads, planes, left: Left::default(), chips, fed, skipped: vec![] }
    }
    pub fn net_of(&self, pad: usize) -> usize { self.b.model.board.pads[self.b.pads[pad].pad].net }
    pub fn chip(&self, pad: usize) -> bool { self.chips[self.b.pads[pad].part] }
    /// (An oscillator is an X as some connectors are, but takes a supply.)
    fn oscillator(&self, part: usize) -> bool { letters(&self.b.refs[part]) == "X" && self.fed[part] && !self.b.libs[part].starts_with("Connector") }
    fn passes_on(&self, pad: usize) -> bool { let i = self.b.pads[pad].part; passes_on(&self.b.refs[i], &self.b.libs[i]) && !self.oscillator(i) }
    /// A net's name as a line of the rules file may say it: without its sheet when no other is called so.
    pub fn said(&self, net: usize) -> String { let n = &self.b.nets[net]; if self.net(leaf(n)) == Some(net) { leaf(n).to_string() } else { n.clone() } }
    pub fn part(&self, pad: usize) -> &'a str { &self.b.refs[self.b.pads[pad].part] }
    /// A net by the name a person writes: whole, or without its sheet when only one net is called so.
    pub fn net(&self, name: &str) -> Option<usize> {
        self.b.net(name).filter(|n| *n != 0).or_else(|| { let mut m = (1..self.b.nets.len()).filter(|i| called(&self.b.nets[*i], name)); match (m.next(), m.next()) { (Some(i), None) => Some(i), _ => None } })
    }
    /// A net's copper, unless it is too large to walk.
    fn graph(&mut self, net: usize) -> Option<NetGraph> {
        let bd = &self.b.model.board;
        let nodes = self.pads[net].len() + bd.vias.iter().filter(|v| v.net == net).count() + 2 * self.b.raw_tracks.iter().filter(|t| t.net == net).count();
        let g = (nodes <= MAX_NODES).then(|| net_graph(self.b, net)).filter(|g| g.edges.len() <= MAX_EDGES);
        if g.is_none() { self.skipped.push(format!("{}: too much copper to walk", leaf(&self.b.nets[net]))) }
        g
    }
    /// Where a supply comes from when nobody says: its power outputs; else a converter's coil (its other side goes to a pin that
    /// switches; a filter's goes to a capacitor to ground or another part's supply); else its one connector. Empty when that does not single it out: a wrong place gives
    /// wrong voltages, so the person is asked.
    fn feed(&self, net: usize) -> Vec<usize> {
        let of = |ok: &dyn Fn(usize) -> bool| self.pads[net].iter().copied().filter(|i| ok(*i)).collect::<Vec<_>>();
        let outs = of(&|i| self.b.pads[i].kind.starts_with("power_out"));
        if !outs.is_empty() { return outs }
        let converter = |i: usize| letters(self.part(i)) == "L" && {
            let part = self.b.pads[i].part;
            let other: BTreeSet<usize> = self.b.pads.iter().enumerate().filter(|(_, p)| p.part == part).map(|(k, _)| self.net_of(k)).filter(|n| *n != net).collect();
            !other.is_empty() && other.iter().all(|n| !self.ground[*n] && !supply_name(&self.b.nets[*n]) && self.pads[*n].iter().any(|k| self.chip(*k)) && !self.pads[*n].iter().any(|k| self.b.pads[*k].kind.starts_with("power_in") || (letters(self.part(*k)) == "C" && self.b.pads.iter().enumerate().any(|(q, p)| p.part == self.b.pads[*k].part && self.ground[self.net_of(q)]))))
        };
        let one = |v: &Vec<usize>| v.iter().map(|i| self.b.pads[*i].part).collect::<BTreeSet<_>>().len() == 1;
        let coils = of(&converter);
        if !coils.is_empty() { return if one(&coils) { coils } else { vec![] } }
        let plugs = of(&|i| matches!(letters(self.part(i)), "J" | "P" | "CN" | "CON" | "X" | "BT" | "BUS") && !self.oscillator(self.b.pads[i].part) || self.b.libs[self.b.pads[i].part].starts_with("Connector"));
        if one(&plugs) { plugs } else { vec![] }
    }
    /// The pads a part's supply current leaves by on ground net `net`: its supply pins there, or pins of no stated type; not an input
    /// tied low, unless it has nothing else there (older symbols call a regulator's ground an input). Never a connector's mounting pads.
    fn grounds(&self, part: usize, net: usize) -> Vec<usize> {
        let all: Vec<usize> = self.pads[net].iter().copied().filter(|i| { let p = &self.b.pads[*i]; p.part == part && !matches!(p.name.rsplit('.').next(), None | Some("" | "MP" | "SH" | "MH")) }).collect();
        let own: Vec<usize> = all.iter().copied().filter(|i| { let k = &self.b.pads[*i].kind; k.starts_with("power_") || matches!(k.split('+').next(), Some("" | "passive" | "free" | "unspecified")) }).collect();
        if own.is_empty() { all } else { own }
    }
    /// Where a supply's current goes back when nobody says: the ground pins of the part that feeds it, or, for a converter's coil, of
    /// the part that drives the coil. With the ground net they are on.
    fn back(&self, net: usize, src: &[usize]) -> Option<(usize, Vec<usize>)> {
        let mut from: BTreeSet<usize> = src.iter().map(|i| self.b.pads[*i].part).collect();
        if src.iter().all(|i| letters(self.part(*i)) == "L") {
            let far: BTreeSet<usize> = self.b.pads.iter().enumerate().filter(|(_, p)| from.contains(&p.part)).map(|(k, _)| self.net_of(k)).filter(|n| *n != net && *n != 0).collect();
            from = far.iter().flat_map(|n| &self.pads[*n]).filter(|i| self.chip(**i)).map(|i| self.b.pads[*i].part).collect();
        }
        (1..self.b.nets.len()).filter(|g| self.ground[*g]).map(|g| (g, from.iter().flat_map(|p| self.grounds(*p, g)).collect::<Vec<_>>())).filter(|x| !x.1.is_empty()).max_by_key(|x| (x.1.len(), std::cmp::Reverse(x.0)))
    }
    fn pairs(&self) -> Vec<Pair> {
        let id: HashMap<&str, usize> = self.b.nets.iter().enumerate().skip(1).map(|(i, n)| (n.as_str(), i)).collect();
        let routed: BTreeSet<usize> = self.b.raw_tracks.iter().map(|t| t.net).collect();
        let signal = |n: usize| !self.ground[n] && !self.supply[n] && routed.contains(&n);
        let mut v: Vec<Pair> = (1..self.b.nets.len()).filter(|p| signal(*p)).filter_map(|p| {
            let n = mates(&self.b.nets[p]).iter().find_map(|m| id.get(m.as_str()).copied()).filter(|n| signal(*n))?;
            Some(Pair { p, n, name: both(leaf(&self.b.nets[p]), leaf(&self.b.nets[n])) })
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
pub(super) fn f(v: Z) -> f64 { v as f64 / 1e6 }
/// A length for a person, in tenths of a millimetre.
pub(super) fn len(v: Z) -> String { format!("{:.1} mm", f(v)) }
/// Whether a length is over its limit by enough to show in tenths of a millimetre: "10.0 mm, the limit is 10.0 mm" tells nobody anything.
pub(super) fn over(v: Z, limit: Z) -> bool { v > limit && len(v) != len(limit) }
pub(super) fn place(p: Pt) -> String { format!("({}, {})", mm(p.x), mm(p.y)) }
/// A finding's anchor. Its text is what the finding's id is made of: what it is about, and no measured number.
pub(super) fn anchor(text: String, p: Pt) -> Anchor { Anchor { doc: "pcb".into(), text, x: f(p.x), y: f(p.y), at: true, ..Default::default() } }
pub(super) fn warn(rule: &str, title: String, detail: String, anchors: Vec<Anchor>, fix: String) -> Finding { Finding { source: SOURCE.into(), severity: "warning".into(), rule: rule.into(), title, detail, anchors, fix, ..Default::default() } }
pub(super) fn some(v: &[String], most: usize) -> String { let s = v.iter().take(most).cloned().collect::<Vec<_>>().join(", "); if v.len() > most { format!("{s} and {} more", v.len() - most) } else { s } }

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
        if b.clock.spent() { return }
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
            let mut long: Vec<(Z, usize)> = at.into_iter().filter(|a| over(a.0, s.decap)).collect();
            long.sort_by_key(|a| (-a.0, a.1));
            let Some((dist, worst)) = long.first().copied() else { continue };
            let from = reach(&g, &node(worst).into_iter().collect::<Vec<_>>());
            let near = here.iter().filter_map(|i| Some((from[node(*i)?]?, v.part(*i)))).min().map_or("", |c| c.1);
            let p = &b.pads[worst];
            let more: Vec<String> = long[1..].iter().map(|(d, i)| format!("{} ({})", b.pads[*i].name, len(*d))).collect();
            out.findings.push(warn("decoupling", format!("{r}: {} capacitor {} away", leaf(name), len(dist)),
                format!("The nearest capacitor to ground for {} on {name} is {near}, {} away along the copper; the limit is {}.{}", p.name, len(dist), len(s.decap), if more.is_empty() { String::new() } else { format!(" Also too far: {}.", some(&more, 6)) }),
                vec![Anchor { reference: r.to_string(), pin: p.name.clone(), net: name.clone(), ..anchor(format!("{r} supply {name}"), p.centre) }],
                format!("Move a capacitor next to {}, or add one there. {}", p.name, off(r))));
        }
    }
}

/// Whether a point is in the plane's opening round a via or pad on `layer`: no gap in it.
pub(super) fn is_near(v: &View, p: Pt, layer: usize) -> bool {
    let bd = &v.b.model.board;
    bd.vias.iter().any(|x| x.l0 <= layer && layer <= x.l1 && dist2(x.c, p) <= (x.dia / 2 + OPENING).pow(2)) || bd.pads.iter().any(|x| x.l0 <= layer && layer <= x.l1 && Rect::new(x.r.x0 - OPENING, x.r.y0 - OPENING, x.r.x1 + OPENING, x.r.y1 + OPENING).has(p))
}
/// A stretch of track with no plane next to it.
struct Bare { len: Z, at: Pt, layer: usize }
/// The stretches of a net with no plane on a neighbouring layer, and where it runs from over one net's plane to over another's.
fn bare(v: &View, net: usize) -> (Vec<Bare>, Vec<(Pt, usize, usize, usize)>) {
    let b = v.b;
    let vias: Vec<(Pt, Z)> = b.model.board.vias.iter().filter(|x| x.net == net).map(|x| (x.c, x.dia / 2 + OPENING)).collect();
    let pads: Vec<Rect> = v.pads[net].iter().map(|i| b.model.board.pads[b.pads[*i].pad].r).map(|r| Rect::new(r.x0 - OPENING, r.y0 - OPENING, r.x1 + OPENING, r.y1 + OPENING)).collect();
    let (mut out, mut splits) = (vec![], vec![]);
    // what plane each piece of track is over first and last, from its ends
    let mut ends: Vec<[(Pt, Option<BTreeSet<usize>>); 2]> = vec![];
    let mut on: Vec<usize> = vec![];
    for t in b.raw_tracks.iter().filter(|t| t.net == net) {
        if b.clock.spent() { return (vec![], vec![]) }
        let mut first: Option<BTreeSet<usize>> = None;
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
                if first.is_none() { first = Some(nets.clone()) }
                over = Some(nets);
            }
        }
        ends.push([(t.a, first), (t.b, over)]); on.push(t.layer);
    }
    // a gap a corner lies in: what is over it before and after is told by the next piece (one all in the gap passes it on)
    for _ in 0..4 { for i in 0..ends.len() { for k in [0, 1] { if ends[i][k].1.is_some() || ends[i][1 - k].1.is_some() { continue }
        let p = ends[i][k].0;
        if let Some(s) = (0..ends.len()).filter(|j| *j != i && on[*j] == on[i]).find_map(|j| ends[j].iter().find(|e| e.0 == p).and_then(|e| e.1.clone())) { ends[i][1 - k].1 = Some(s) }
    } } }
    for i in 0..ends.len() { for j in i + 1..ends.len() { if on[i] != on[j] { continue }
        for (p, s) in &ends[i] { for (q, u) in &ends[j] { if let (true, Some(s), Some(u)) = (p == q, s, u) { if s.is_disjoint(u) { splits.push((*p, on[i], *s.first().unwrap(), *u.first().unwrap())) } } } }
    } }
    (out, splits)
}

fn return_path(v: &View, s: &Settings, x: &Route, out: &mut Report) {
    let b = v.b;
    let (mut worst, mut splits): (Option<(Z, usize, Bare)>, Vec<(Pt, usize, usize, usize)>) = (None, vec![]);
    for net in x.nets.iter().copied() {
        let (runs, cross) = bare(v, net);
        splits.extend(cross);
        let total: Z = runs.iter().map(|r| r.len).sum();
        let Some(longest) = runs.into_iter().max_by_key(|r| r.len) else { continue };
        if total > s.ret && worst.as_ref().is_none_or(|w| total > w.0) { worst = Some((total, net, longest)) }
    }
    let fix = format!("Route it over an unbroken ground plane, or close the gap in the plane under it. If the signal is slow enough not to matter, `auto off return {}` in the board's .kicad_formal file ends the warning", v.said(x.nets[0]));
    let split = splits.first().map(|(p, layer, m, n)| (*p, *layer, format!("on {} near {} it passes from over {} to over {}", b.layers[*layer], place(*p), b.nets[*m], b.nets[*n])));
    if let Some((total, net, at)) = worst {
        out.findings.push(warn("return_path", format!("{}: no plane under part of the {}", x.name, x.who()),
            format!("{} runs {} with no ground or supply plane on the layer next to it; the longest stretch is on {} near {}. Its return current has to go another way round, which radiates and spoils the impedance.{}", b.nets[net], len(total), b.layers[at.layer], place(at.at), split.map_or(String::new(), |s| format!(" Also, {}.", s.2))),
            vec![Anchor { net: b.nets[net].clone(), layer: b.layers[at.layer].clone(), ..anchor(format!("{} {} plane", x.who(), b.nets[x.nets[0]]), at.at) }], fix.clone()));
    } else if let Some((p, layer, what)) = split {
        out.findings.push(warn("return_path", format!("{}: crosses a split in its plane", x.name),
            format!("It has no plane that runs on under it: {what}. Its return current has to go round the gap."),
            vec![Anchor { net: b.nets[x.nets[0]].clone(), layer: b.layers[layer].clone(), ..anchor(format!("{} {} plane", x.who(), b.nets[x.nets[0]]), p) }], fix));
    }
}

/// Answers what it did not look at.
fn stitch(v: &View, s: &Settings, x: &Route, out: &mut Report) -> Option<String> {
    let b = v.b;
    let bd = &b.model.board;
    // the planes next to a layer that are there round a via, beyond the opening in them
    let planes = |l: usize, h: &super::pcb::Via| -> BTreeSet<(usize, usize)> {
        let r = f(h.dia / 2 + 2 * OPENING);
        let round: Vec<Pt> = (0..12).map(|k| { let (sin, cos) = (k as f64 * std::f64::consts::TAU / 12.0).sin_cos(); Pt { x: h.c.x + (r * cos * 1e6) as Z, y: h.c.y + (r * sin * 1e6) as Z } }).collect();
        [l.checked_sub(1), Some(l + 1)].into_iter().flatten().filter(|k| *k < v.planes.len()).flat_map(|k| v.planes[k].iter().filter(|(bx, f)| round.iter().any(|p| bx.has(*p) && inside_eo(&f.poly, *p))).map(move |(_, f)| (k, f.net))).collect()
    };
    // a ground via or through pad near it that goes from the one plane to the other
    let near = |c: Pt, from: &[usize], to: &[usize]| {
        let joins = |l0: usize, l1: usize| from.iter().any(|a| l0 <= *a && *a <= l1) && to.iter().any(|a| l0 <= *a && *a <= l1);
        bd.vias.iter().any(|g| v.ground[g.net] && dist2(g.c, c) <= s.stitch * s.stitch && joins(g.l0, g.l1)) || bd.pads.iter().any(|p| v.ground[p.net] && p.l0 < p.l1 && dist2(Pt { x: (p.r.x0 + p.r.x1) / 2, y: (p.r.y0 + p.r.y1) / 2 }, c) <= s.stitch * s.stitch && joins(p.l0, p.l1))
    };
    let mut alone: Vec<(Pt, usize)> = vec![];
    // from over ground to over a supply: a capacitor has to carry the return current across
    let mut mixed: Option<(Pt, usize, usize)> = None;
    for h in bd.vias.iter().filter(|h| x.nets.contains(&h.net)) {
        let on: BTreeSet<usize> = b.raw_tracks.iter().filter(|t: &&Track| t.net == h.net && h.l0 <= t.layer && t.layer <= h.l1 && [t.a, t.b].iter().any(|e| dist2(*e, h.c) <= (h.dia / 2) * (h.dia / 2))).map(|t| t.layer).collect();
        let (Some(l0), Some(l1)) = (on.first(), on.last()) else { continue };
        if l0 == l1 { continue }
        if b.clock.spent() { return None }
        let (p0, p1) = (planes(*l0, h), planes(*l1, h));
        // the same plane on both sides of the via carries the return current on; no plane at all is `return_path`'s to say
        if p0.is_empty() || p1.is_empty() || !p0.is_disjoint(&p1) { continue }
        let ground = |p: &BTreeSet<(usize, usize)>| p.iter().filter(|x| v.ground[x.1]).map(|x| x.0).collect::<Vec<_>>();
        let (g0, g1) = (ground(&p0), ground(&p1));
        // (two supply planes of one net are joined by its vias as two of ground are)
        if g0.is_empty() || g1.is_empty() { let (m, n) = (p0.first().unwrap().1, p1.first().unwrap().1); if m != n && mixed.is_none() { mixed = Some((h.c, m, n)) } continue }
        if !near(h.c, &g0, &g1) { alone.push((h.c, h.net)) }
    }
    let said = mixed.map(|(p, m, n)| format!("{}: at its via near {} its plane changes from {} to {}; whether a capacitor joins the two there was not looked at", x.name, place(p), leaf(&b.nets[m]), leaf(&b.nets[n])));
    let Some((at, net)) = alone.first().copied() else { return said };
    out.findings.push(warn("stitching", format!("{}: no ground via at its layer change", x.name),
        format!("{} no ground via or through pad within {}: {}. The return current changes plane there too, and needs its own way down.", if alone.len() == 1 { format!("A via of the {} has", x.who()) } else { format!("{} vias of the {} have", alone.len(), x.who()) }, len(s.stitch), some(&alone.iter().map(|a| place(a.0)).collect::<Vec<_>>(), 4)),
        vec![Anchor { net: b.nets[net].clone(), ..anchor(format!("{} {} vias", x.who(), b.nets[x.nets[0]]), at) }],
        format!("Put a ground via beside each via of the {}, joining the ground planes of both layers", x.who())));
    said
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
    if !over((lp - ln).abs(), s.skew) { return }
    let at = b.pads[pp[&x][0]].centre;
    out.findings.push(warn("skew", format!("{}: sides differ by {}", pair.name, len((lp - ln).abs())),
        format!("From {} to {}, {} is {} and {} is {}: {} apart, the limit is {}.", b.refs[x], b.refs[y], leaf(&b.nets[pair.p]), len(lp), leaf(&b.nets[pair.n]), len(ln), len((lp - ln).abs()), len(s.skew)),
        vec![Anchor { reference: b.refs[x].clone(), net: b.nets[pair.p].clone(), ..anchor(format!("pair {} length", b.nets[pair.p]), at) }],
        "Lengthen the shorter side near the end where the two part, or set the interface's own limit with `limit skew MM` in the board's .kicad_formal file".into()));
}

/// A track or pair as it runs: a stretch, its impedance there and the cut it is of.
struct Stretch { len: f64, ohms: f64, at: Pt, cut: Cut }
/// Impedances worked out so far, by their cut.
#[derive(Default)]
struct Cuts { stack: Option<Stack>, known: HashMap<Vec<i64>, Option<f64>>, /* there were more than are worked out */ full: bool }
/// A cut with what the field does not feel left out: copper beyond `reach`, and the edges of planes in steps of a twentieth of how far
/// they are from the tracks, so that the many nearly equal cuts along a track are worked out once.
pub(super) fn tidy(s: &Stack, mut c: Cut, near: f64) -> Cut {
    let own = s.copper[c.layer];
    let (lo, hi) = (c.line.0.min(c.mate.map_or(f64::MAX, |m| m.0)), c.line.1.max(c.mate.map_or(f64::MIN, |m| m.1)));
    // (a cut goes to `reach` from the tracks; a plane that goes on there goes on)
    let (left, right) = (lo - c.reach, hi + c.reach);
    let still: Vec<Vec<(f64, f64)>> = c.still.iter().enumerate().map(|(l, runs)| {
        let deep = if l == c.layer { 0.0 } else { (s.copper[l].0 - own.1).max(own.0 - s.copper[l].1).min(near.max(0.05) * 4.0) };
        let round = |x: f64| if x <= left { left - 1.0 } else if x >= right { right + 1.0 } else { let step = 2f64.powf((0.05 * away(&c, x).max(0.5 * deep).max(0.02)).log2().floor()); (x / step).round() * step };
        let mut out: Vec<(f64, f64)> = vec![];
        for (p, q) in runs { let (p, q) = (round(*p), round(*q)); if q <= p || q <= left || p >= right { continue } match out.last_mut() { Some(o) if p <= o.1 => o.1 = o.1.max(q), _ => out.push((p, q)) } }
        out
    }).collect();
    c.still = still;
    c
}
fn key(c: &Cut) -> Vec<i64> {
    let um = |v: f64| (v * 1e3).round() as i64;
    // (a track's own width and gap to 2 µm)
    let two = |v: f64| (v * 5e2).round() as i64;
    let mut k = vec![c.layer as i64, two(c.line.1 - c.line.0), c.mate.map_or(0, |m| two(m.0)), c.mate.map_or(0, |m| two(m.1)), um(c.reach)];
    for l in &c.still { k.push(i64::MIN); k.extend(l.iter().flat_map(|i| [um(i.0), um(i.1)])) }
    k
}
/// The cut with its tracks `w` wide, as far apart as they are, and the copper beside them as near.
fn widened(c: &Cut, w: f64) -> Cut {
    let mut c = c.clone();
    let (lo, hi) = (c.line.0.min(c.mate.map_or(f64::MAX, |m| m.0)), c.line.1.max(c.mate.map_or(f64::MIN, |m| m.1)));
    let (wl, wm) = (c.line.1 - c.line.0, c.mate.map_or(0.0, |m| m.1 - m.0));
    let grow = |i: (f64, f64)| if c.mate.is_none() { let x = (i.0 + i.1) / 2.0; (x - w / 2.0, x + w / 2.0) } else if i.0 == lo { (i.1 - w, i.1) } else { (i.0, i.0 + w) };
    let (line, mate) = (grow(c.line), c.mate.map(grow));
    // how much farther out the outer edges are now, left and right
    let (dl, dr) = match c.mate { None => ((w - wl) / 2.0, (w - wl) / 2.0), Some(_) => if c.line.0 == lo { (w - wl, w - wm) } else { (w - wm, w - wl) } };
    let move_ = |x: f64| if x <= lo { x - dl } else if x >= hi { x + dr } else { x };
    for i in &mut c.still[c.layer] { *i = (move_(i.0), move_(i.1)) }
    c.line = line; c.mate = mate;
    c
}
/// The width that gives `want` ohms in this cut, to 0.01 mm: None when none from 0.08 to 3 mm does.
fn width_for(s: &Stack, c: &Cut, want: f64) -> Option<f64> {
    let z = |w: f64| impedance::ohms(s, &widened(c, w));
    let (mut lo, mut hi) = (0.08f64, 3.0f64);
    if z(lo)? < want || z(hi)? > want { return None }
    while hi / lo > 1.02 { let m = (lo * hi).sqrt(); if z(m)? > want { lo = m } else { hi = m } }
    Some(((lo * hi).sqrt() * 100.0).round() / 100.0)
}
/// A net or a pair with the impedance worked out along it.
pub(super) struct Line { name: String, nets: Vec<usize>, pub want: Option<f64>, run: Vec<Stretch>, /* too much of it is off */ pub bad: bool, /* what the fab's tolerances make of it */ range: Option<Range> }
impl Line {
    /// The cut in the middle of its impedances, and how often it counts: twice for a pair whose sides run apart.
    pub fn middle(&self) -> Option<(&Cut, f64)> {
        let mut by: Vec<&Stretch> = self.run.iter().collect();
        by.sort_by(|a, b| a.ohms.total_cmp(&b.ohms));
        let r = by.get(part(&by, 0.5))?;
        Some((&r.cut, if self.nets.len() == 2 && r.cut.mate.is_none() { 2.0 } else { 1.0 }))
    }
}
/// The stretch of a run sorted by impedance that `share` of its length is under.
fn part(by: &[&Stretch], share: f64) -> usize { let all: f64 = by.iter().map(|r| r.len).sum(); let mut sum = 0.0; by.iter().position(|r| { sum += r.len; sum >= share * all }).unwrap_or(by.len().saturating_sub(1)) }
fn ohms(v: f64) -> String { format!("{v:.0} Ω") }
/// The impedance of every pair, and of the nets a person names, against what each wants.
/// `held`: the stackup is held against the fab's, which says more than that it looks like nobody's.
fn lines(v: &mut View, s: &Settings, pairs: &[Pair], held: bool, out: &mut Report, errs: &mut Vec<String>) -> Vec<Line> {
    let b = v.b;
    let mut told: BTreeMap<usize, f64> = BTreeMap::new();
    for (n, z) in &s.wanted { match v.net(n) { Some(net) => { told.insert(net, f(*z)); } None => errs.push(format!("impedance {n}: no such net")) } }
    let mut todo: Vec<(String, Vec<usize>, Option<f64>)> = vec![];
    for p in pairs { if s.on("impedance", &[&b.nets[p.p], &b.nets[p.n]]) { let (x, y) = (told.remove(&p.p), told.remove(&p.n)); todo.push((p.name.clone(), vec![p.p, p.n], x.or(y).or_else(|| wanted(&b.nets[p.p])))) } }
    for (net, z) in told { if s.on("impedance", &[&b.nets[net]]) { todo.push((leaf(&b.nets[net]).to_string(), vec![net], Some(z))) } }
    if todo.is_empty() { return vec![] }
    // how thick the laminate is between the layers of a many-layered board is not to be guessed
    if !b.stacked && b.layers.len() > 2 { v.skipped.push("impedance: the board file has no stackup (File, Board Setup, Physical Stackup)".into()); return vec![] }
    let mut cuts = Cuts::default();
    let mut all: Vec<Line> = vec![];
    for (name, nets, want) in todo {
        let run = cuts.along(v, nets[0], nets.get(1).copied());
        if run.is_empty() { if v.b.raw_tracks.iter().any(|t| t.net == nets[0]) && nets.len() == 1 { v.skipped.push(format!("impedance of {name}: no plane near it")) } continue }
        out.checked.lines += 1;
        all.push(Line { name, nets, want, run, bad: false, range: None });
    }
    if cuts.full { v.skipped.push("impedance: not every place, the tracks' surroundings differ too much".into()) }
    let Some(st) = cuts.stack else { return all };
    let ranges = side_by_side(&all, |x| x.middle().filter(|_| s.on("tolerance", &x.nets.iter().map(|n| b.nets[*n].as_str()).collect::<Vec<_>>())).and_then(|(c, _)| if b.clock.spent() { None } else { spread::range(&st, c, &s.tol) }));
    for (x, r) in all.iter_mut().zip(ranges) { x.range = r }
    let gaps: Vec<f64> = st.copper.windows(2).map(|c| c[1].0 - c[0].1).collect();
    let even = if !held && gaps.len() > 2 && gaps.iter().all(|g| (g / gaps[0] - 1.0).abs() < 0.02) { format!(" The stackup has all its laminate equally thick ({:.2} mm), which few fabs make: enter the fab's in Board Setup, as these figures rest on it.", gaps[0]) } else { String::new() };
    let (mut results, mut heads, mut ask) = (vec![], vec![], vec![]);
    for x in &mut all {
        if b.clock.spent() { return vec![] }
        let total: f64 = x.run.iter().map(|r| r.len).sum();
        let mut by: Vec<&Stretch> = x.run.iter().collect();
        by.sort_by(|a, b| a.ohms.total_cmp(&b.ohms));
        let (lo, mid, hi) = (by[part(&by, 0.05)].ohms, by[part(&by, 0.5)].ohms, by[part(&by, 0.95)].ohms);
        out.figures.push(Figure { unit: Unit::Ohms, name: x.name.clone(), value: mid, want: x.want, spread: x.range.map(|r| (mid * r.likely.0, mid * r.likely.1)) });
        heads.push(format!("{}: {}", x.name, ohms(mid)));
        results.push(format!("{} {}{} over {total:.0} mm{}", x.name, ohms(mid), if hi - lo < 1.5 { String::new() } else { format!(" ({lo:.0} to {hi:.0})") }, x.want.map_or(String::new(), |w| format!(", {w:.0} wanted")) + &x.range.map_or(String::new(), |r| format!("; as made {:.0} to {:.0}, at worst {:.0} to {:.0}", mid * r.likely.0, mid * r.likely.1, mid * r.worst.0, mid * r.worst.1) + &s.tol.control.as_ref().filter(|_| { let h = r.held(&s.tol); (r.likely.1 - r.likely.0 - h.1 + h.0) * mid >= 3.0 }).map_or(String::new(), |c| { let h = r.held(&s.tol); format!("; {:.0} to {:.0} {}", mid * h.0, mid * h.1, if c.ordered { "with impedance control" } else { "by the fab's own table" }) }))));
        let Some(want) = x.want else { continue };
        let off: Vec<&Stretch> = by.iter().filter(|r| (r.ohms / want - 1.0).abs() * 100.0 > f(s.ohms)).copied().collect();
        let much: f64 = off.iter().map(|r| r.len).sum();
        if much <= SHORT { match varied(v, s, &st, x, want, &by) { Some(Ok(y)) => out.findings.push(y), Some(Err(t)) => ask.push(t), None => {} } continue }
        x.bad = true;
        // the shape most of it has, and the middle one of those
        let shape = |r: &Stretch| (r.cut.layer, (r.cut.line.1 * 200.0).round() as i64, r.cut.mate.map(|_| ((gap(&r.cut) / 0.15).ln() / 0.4).round() as i64));
        let mut sum: BTreeMap<_, f64> = BTreeMap::new();
        for r in &off { *sum.entry(shape(r)).or_default() += r.len }
        let most = sum.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|m| *m.0);
        let same: Vec<&Stretch> = off.iter().filter(|r| Some(shape(r)) == most).copied().collect();
        let r = same[part(&same, 0.5)];
        let w = r.cut.line.1 - r.cut.line.0;
        let two = x.nets.len() == 2;
        let how = match r.cut.mate { Some(_) => format!("{w:.2} mm wide and {:.2} mm apart", gap(&r.cut)), None if two => format!("{w:.2} mm wide and not side by side"), None => format!("{w:.2} mm wide") };
        let plane = (0..b.layers.len()).filter(|l| *l != r.cut.layer && r.cut.still[*l].iter().any(|i| i.0 <= 0.0 && i.1 >= 0.0)).map(|l| ((st.copper[l].0 - st.copper[r.cut.layer].1).max(st.copper[r.cut.layer].0 - st.copper[l].1), l)).min_by(|a, b| a.0.total_cmp(&b.0));
        let under = plane.map_or("no plane is over or under them there".to_string(), |(d, l)| format!("the nearest plane is on {}, {d:.2} mm away", b.layers[l]));
        let cure = match width_for(&st, &r.cut, want) {
            Some(to) if two && r.cut.mate.is_some() => format!("With the same gap and stackup, {to:.2} mm wide tracks give {}{}", ohms(want), if to > 0.5 { "; so does a plane nearer to them (a board of more layers)" } else { "" }),
            _ if two && r.cut.mate.is_none() => "Route the two side by side: apart, each is a track of its own".into(),
            Some(to) => format!("With the same stackup, a track {to:.2} mm wide gives {}", ohms(want)),
            None => format!("No width gives {} here: change the gap, or have a plane nearer to the tracks", ohms(want)),
        };
        out.findings.push(warn("impedance", format!("{}: {}, not {}", x.name, ohms(r.ohms), ohms(want)),
            format!("{} more than {} % off. Most of that is {}: {how} on {} near {}, and {under}.{even}", if total - much < 0.5 { format!("All {total:.0} mm are") } else { format!("{much:.0} mm of {total:.0} mm are") }, f(s.ohms), ohms(r.ohms), b.layers[r.cut.layer], place(r.at)),
            vec![Anchor { net: b.nets[x.nets[0]].clone(), layer: b.layers[r.cut.layer].clone(), ..anchor(format!("pair {} impedance", b.nets[x.nets[0]]), r.at) }],
            format!("{cure}. Check the figure with the fab's calculator. A slow signal (USB at 12 Mbit/s) needs none of this: `auto off impedance {}` in the board's .kicad_formal file; for another value, `impedance {} OHMS`", v.said(x.nets[0]), v.said(x.nets[0]))));
    }
    if results.is_empty() { return all }
    let blind: Vec<String> = all.iter().filter(|x| x.want.is_none()).map(|x| x.name.clone()).collect();
    // the stackup's sentence once: with the warnings when there are any
    let even = if out.findings.iter().any(|x| x.rule == "impedance") { String::new() } else { even };
    let title = format!("{}{}", heads[0], if heads.len() > 1 { format!(" and {} more", heads.len() - 1) } else { String::new() });
    out.findings.push(note("impedance_figures", "info", &title, format!("{}.{}{}{even}", results.join("\n"), if all.iter().any(|x| x.range.is_some()) { format!("\nAs made: {}. At worst: all of it at once.", s.tol.say()) } else { String::new() }, if blind.is_empty() { String::new() } else { format!("\nWhat {} should have is not known: say it with `impedance NET OHMS` in the board's .kicad_formal file.", some(&blind, 4)) }), &some(&ask, 4)));
    all
}
/// A line that is right as drawn, against what the fab's tolerances are likely to make of it. A warning when another width would keep
/// it within the limit; else what to ask of the fab: no drawing helps then, and to warn of that would be to warn of every board.
fn varied(v: &View, s: &Settings, st: &Stack, x: &Line, want: f64, by: &[&Stretch]) -> Option<Result<Finding, String>> {
    let b = v.b;
    let (r, most) = (x.range?, f(s.ohms) / 100.0);
    let (least, top) = (want * (1.0 - most), want * (1.0 + most));
    let off = |(lo, hi): (f64, f64)| by.iter().filter(|p| p.ohms * lo < least || p.ohms * hi > top).copied().collect::<Vec<&Stretch>>();
    let much = |v: &[&Stretch]| v.iter().map(|p| p.len).sum::<f64>() > SHORT;
    let held = r.held(&s.tol);
    let bad = off(held);
    let ask = || match &s.tol.control {
        Some(c) if c.ordered => format!("Order the board with impedance control and give {} for {}: {} then holds it to ±{:.0} %", ohms(want), x.name, c.fab, c.part * 100.0),
        _ => format!("The fab's tolerances alone can put {} past its limit, whatever the drawing: ask the fab whether it controls impedances", x.name),
    };
    if !much(&bad) { return (much(&off(r.likely)) && s.tol.control.as_ref().is_some_and(|c| c.ordered)).then(|| Err(ask())) }
    if held.0 < 1.0 - most || held.1 > 1.0 + most { return Some(Err(ask())) }
    let p = bad[part(&bad, 0.5)];
    let (lo, hi) = (p.ohms * held.0, p.ohms * held.1);
    let far = if hi / top > least / lo { hi } else { lo };
    let (net, w) = (v.said(x.nets[0]), p.cut.line.1 - p.cut.line.0);
    let cure = if x.nets.len() == 2 && p.cut.mate.is_none() { "Route the two side by side, at a width that gives it".to_string() }
        else { match width_for(st, &p.cut, want) { Some(to) => format!("Tracks {to:.2} mm wide instead of {w:.2} give {}, and then the boards stay within the limit", ohms(want)), None => format!("Change the gap or the stackup so that it is nearer to {}", ohms(want)) } };
    let vary = match &s.tol.control {
        Some(c) if held != r.likely => format!("{} holds an impedance to ±{:.0} % {}: that makes {lo:.0} to {hi:.0} Ω", c.fab, c.part * 100.0, if c.ordered { "when the order asks for it" } else { "by its own table of tracks" }),
        _ => format!("With {}, it is likely to be {lo:.0} to {hi:.0} Ω, mostly by the {}", s.tol.say(), r.most),
    };
    Some(Ok(warn("impedance_range", format!("{}: {} by the drawing, but may be made {}", x.name, ohms(p.ohms), ohms(far)),
        format!("The drawing is within {} % of the {} wanted, but the boards made will vary. {vary}, and the limit is {least:.0} to {top:.0} Ω.", f(s.ohms), ohms(want)),
        vec![Anchor { net: b.nets[x.nets[0]].clone(), layer: b.layers[p.cut.layer].clone(), ..anchor(format!("pair {} impedance as made", b.nets[x.nets[0]]), p.at) }],
        format!("{cure}. If the interface takes more, set `limit impedance PERCENT` in the board's .kicad_formal file; `auto off tolerance {net}` ends this"))))
}
/// How far apart the two tracks of a cut are.
fn gap(c: &Cut) -> f64 { c.mate.map_or(0.0, |m| if m.0 > c.line.0 { m.0 - c.line.1 } else { c.line.0 - m.1 }) }
pub(super) fn stack(b: &Pcb) -> Stack { Stack { copper: (0..b.layers.len()).map(|l| (f(b.depth[l] - b.copper[l]), f(b.depth[l]))).collect(), er: b.er.clone(), mask: b.mask } }
/// Where a line meets a polygon: the stretches of the line inside, by even and odd. `at` gives a point's place along the line and how
/// far it is to the side of it.
pub(super) fn inside(poly: &[Pt], at: &dyn Fn(Pt) -> (f64, f64), out: &mut Vec<(f64, f64)>) {
    let mut xs: Vec<f64> = vec![];
    let Some(mut a) = poly.last().map(|p| at(*p)) else { return };
    for p in poly { let q = at(*p); if (a.1 <= 0.0) != (q.1 <= 0.0) { xs.push(a.0 + (q.0 - a.0) * a.1 / (a.1 - q.1)) } a = q }
    xs.sort_by(f64::total_cmp);
    out.extend(xs.chunks_exact(2).map(|c| (c[0], c[1])));
}
impl Cuts {
    /// The impedance along a net, beside its mate where that runs next to it.
    fn along(&mut self, v: &View, net: usize, other: Option<usize>) -> Vec<Stretch> {
        let b = v.b;
        let s = self.stack.get_or_insert_with(|| stack(b)).clone();
        let thick = s.copper.last().map_or(0.0, |c| c.1) - s.copper[0].0;
        let mut out = vec![];
        for t in b.raw_tracks.iter().filter(|t| t.net == net) {
            let l = f(isqrt(dist2(t.a, t.b)).unwrap_or(0));
            if l < 1e-3 { continue }
            let d = (f(t.b.x - t.a.x) / l, f(t.b.y - t.a.y) / l);
            let n = (l / EVERY).ceil().max(1.0);
            for k in 0..n as usize {
                if b.clock.spent() { return vec![] }
                let along = l * (k as f64 + 0.5) / n;
                let c = (f(t.a.x) + d.0 * along, f(t.a.y) + d.1 * along);
                let at = Pt { x: (c.0 * 1e6) as Z, y: (c.1 * 1e6) as Z };
                // under its own pads and round its vias a track is not a line
                if v.pads[net].iter().any(|i| { let p = &b.model.board.pads[b.pads[*i].pad]; p.l0 <= t.layer && t.layer <= p.l1 && p.r.has(at) }) { continue }
                let w = f(t.w);
                // the mate's nearest place, and how wide it is there; the cut goes through it, unless it is rather ahead than beside
                let beside = other.and_then(|m| b.raw_tracks.iter().filter(|o| o.net == m && o.layer == t.layer).map(|o| {
                    let (p, q) = ((f(o.a.x) - c.0, f(o.a.y) - c.1), (f(o.b.x - o.a.x), f(o.b.y - o.a.y)));
                    let on = (-(p.0 * q.0 + p.1 * q.1) / (q.0 * q.0 + q.1 * q.1).max(1e-12)).clamp(0.0, 1.0);
                    let to = (p.0 + on * q.0, p.1 + on * q.1);
                    (to.0.hypot(to.1), to, f(o.w))
                }).min_by(|a, b| a.0.total_cmp(&b.0))).filter(|(far, to, wide)| *far > (w + wide) / 2.0 + 1e-3 && (to.0 * d.0 + to.1 * d.1).abs() < 0.7 * far);
                let a = beside.map_or((d.1, -d.0), |(far, to, _)| (to.0 / far, to.1 / far));
                // a point's place along the cut, and its distance from the cut
                let place = |p: Pt| { let q = (f(p.x) - c.0, f(p.y) - c.1); (q.0 * a.0 + q.1 * a.1, q.1 * a.0 - q.0 * a.1) };
                // the planes across the cut; those farther out than the tracks' field are cut off in `tidy`
                let wide = 8.0 * thick + w;
                let still: Vec<Vec<(f64, f64)>> = (0..b.layers.len()).map(|l| {
                    let mut runs = vec![];
                    let far = (wide * 1e6) as Z;
                    for (r, fill) in &v.planes[l] { if r.x0 - far <= at.x && at.x <= r.x1 + far && r.y0 - far <= at.y && at.y <= r.y1 + far { inside(&fill.poly, &place, &mut runs) } }
                    runs.sort_by(|a: &(f64, f64), b| a.0.total_cmp(&b.0));
                    runs
                }).collect();
                let own = s.copper[t.layer];
                let near = (0..still.len()).filter(|l| *l != t.layer && still[*l].iter().any(|i| i.0 <= 0.0 && i.1 >= 0.0)).map(|l| (s.copper[l].0 - own.1).max(own.0 - s.copper[l].1)).fold(thick, f64::min);
                // (and not where another net's copper is: the mate has ended there)
                let mate = beside.map(|(far, _, wide)| (far, wide)).filter(|m| m.0 < 4.0 * near.max(w) && !still[t.layer].iter().any(|i| i.0 < m.0 && m.0 < i.1));
                let cut = tidy(&s, Cut { layer: t.layer, line: (-w / 2.0, w / 2.0), mate: mate.map(|(x, w)| (x - w / 2.0, x + w / 2.0)), still, reach: (8.0 * near).max(1.0) }, near);
                out.push(Stretch { len: l / n, ohms: 0.0, at, cut });
            }
        }
        self.solve(&s, &out, &b.clock);
        // a pair that does not run side by side somewhere: each of the two to the planes, one after the other
        out.retain_mut(|r| match self.known.get(&key(&r.cut)) { Some(Some(z)) => { r.ohms = if other.is_some() && r.cut.mate.is_none() { 2.0 * z } else { *z }; true } _ => false });
        out
    }
    /// Work out the cuts not known yet, a few at a time side by side.
    fn solve(&mut self, s: &Stack, run: &[Stretch], clock: &Clock) {
        let mut new: BTreeMap<Vec<i64>, &Cut> = run.iter().map(|r| (key(&r.cut), &r.cut)).filter(|(k, _)| !self.known.contains_key(k)).collect();
        while self.known.len() + new.len() > MOST_CUTS { new.pop_last(); self.full = true }
        let new: Vec<_> = new.into_iter().collect();
        let done = side_by_side(&new, |(_, c)| if clock.spent() { None } else { impedance::ohms(s, c) });
        self.known.extend(new.into_iter().map(|(k, _)| k).zip(done));
    }
}
/// `work` on each of `all`, a few at a time. (One that fails gives nothing.)
fn side_by_side<T: Sync, R: Send>(all: &[T], work: impl Fn(&T) -> Option<R> + Sync) -> Vec<Option<R>> {
    let hands = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4).min(all.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = || { let mut done = vec![]; loop { let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed); match all.get(i) { Some(x) => done.push((i, work(x))), None => break done } } };
    let mut out: Vec<Option<R>> = all.iter().map(|_| None).collect();
    let done: Vec<_> = std::thread::scope(|t| { let hs: Vec<_> = (0..hands).map(|_| t.spawn(one)).collect(); hs.into_iter().filter_map(|h| h.join().ok()).flatten().collect() });
    for (i, r) in done { out[i] = r }
    out
}
/// The least warming worth a word in a note, °C.
const WARM: f64 = 5.0;
fn volts(v: f64) -> String { if v < 0.9995 { format!("{:.0} mV", v * 1e3) } else { format!("{v:.2} V") } }
fn amps(a: f64) -> String { if a < 0.9995 { format!("{:.0} mA", a * 1e3) } else { format!("{a:.2} A") } }

/// A supply solved: the current each part draws of it through which pads, and where the current comes in and goes back.
struct Fed<'a> { net: usize, from: String, all: String, amps: f64, nominal: Option<f64>, parts: Vec<(&'a str, f64, Vec<usize>)>, done: Solved, back: Option<(usize, Vec<usize>)>,
    /// what each part's ground is lifted by, over the ground at the source (V)
    lift: HashMap<&'a str, f64>,
    /// parts whose way back is not known
    unknown: Vec<&'a str> }

/// The declared loads of each supply, all drawn at once: what is left of the voltage at each, and how warm the copper runs.
fn supply(v: &mut View, s: &Settings, out: &mut Report, errs: &mut Vec<String>) {
    let b = v.b;
    let mut nets: BTreeMap<usize, Vec<(&str, Z)>> = BTreeMap::new();
    for (r, n, ma) in &s.loads {
        let Some(net) = v.net(n) else { errs.push(format!("load {r}: no net {n}")); continue };
        if !v.pads[net].iter().any(|i| v.part(*i) == r) { errs.push(format!("load {r}: no pad of it is on {n}")); continue }
        let l = nets.entry(net).or_default();
        match l.iter_mut().find(|x| x.0 == r) { Some(x) => { errs.push(format!("load {r} {n}: said twice; {} mA is taken", (*ma).max(x.1))); x.1 = x.1.max(*ma) } None => l.push((r, *ma)) }
    }
    let mut fed: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut ends: HashMap<usize, (usize, Vec<usize>)> = HashMap::new();
    for (n, p, g) in &s.sources {
        let Some(net) = v.net(n) else { errs.push(format!("source {n}: no such net")); continue };
        match v.pads[net].iter().filter(|i| b.pads[**i].name == *p).copied().collect::<Vec<_>>() { q if q.is_empty() => errs.push(format!("source {n}: no pad {p} on it")), q => fed.entry(net).or_default().extend(q) }
        let Some(g) = g else { continue };
        let at: Vec<usize> = (0..b.pads.len()).filter(|i| b.pads[*i].name == *g && v.net_of(*i) != 0 && v.net_of(*i) != net).collect();
        match at.first().map(|i| v.net_of(*i)) {
            None => errs.push(format!("source {n}: no pad {g} on another net, for the way back")),
            Some(k) => { let e = ends.entry(net).or_insert((k, vec![])); if e.0 == k { e.1.extend(at.into_iter().filter(|i| v.net_of(*i) == k)) } else { errs.push(format!("source {n}: {g} is on another ground than the line before")) } }
        }
    }
    let mut told: HashMap<usize, f64> = HashMap::new();
    for (n, u) in &s.volts { match v.net(n) { Some(net) => { told.insert(net, f(*u)); } None => errs.push(format!("voltage {n}: no such net")) } }
    let mut solved: Vec<Fed> = vec![];
    for (net, loads) in nets {
        let name = &b.nets[net];
        if !s.on("supply", &[name]) { continue }
        let src: Vec<usize> = fed.remove(&net).unwrap_or_else(|| v.feed(net));
        if src.is_empty() { errs.push(format!("load on {}: it is not clear what feeds it; say so with `source {} REF.PAD`", leaf(name), v.said(net))); continue }
        let ids: Vec<usize> = src.iter().map(|i| b.pads[*i].pad).collect();
        let copper = Copper::new(b, net, v.left);
        let reached = copper.reached(&ids);
        // a part draws through all its pins on the net alike
        let (mut draws, mut parts): (Vec<(usize, f64)>, Vec<(&str, f64, Vec<usize>)>) = (vec![], vec![]);
        for (r, ma) in &loads {
            let pins: Vec<usize> = v.pads[net].iter().copied().filter(|i| v.part(*i) == *r && !src.contains(i) && reached.binary_search(&b.pads[*i].pad).is_ok()).collect();
            if pins.is_empty() { v.skipped.push(format!("{r} on {}: not routed to its supply", leaf(name))); continue }
            let a = *ma as f64 / 1e3;
            draws.extend(pins.iter().map(|i| (b.pads[*i].pad, a / pins.len() as f64)));
            parts.push((r, a, pins));
        }
        if parts.is_empty() { continue }
        let Some(done) = copper.solve(&ids, &draws).map(|d| with_zones(&copper, s, name, d)) else { v.skipped.push(format!("{}: its currents could not be solved", leaf(name))); continue };
        out.checked.supplies += 1;
        let guess = !s.sources.iter().any(|(n, _, _)| v.net(n) == Some(net)) && !b.pads[src[0]].kind.starts_with("power_out");
        solved.push(Fed { net, from: some(&src.iter().map(|i| b.pads[*i].name.clone()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>(), 3) + if guess { " (taken to be its source)" } else { "" },
            all: parts.iter().map(|(r, a, _)| format!("{r} {}", amps(*a))).collect::<Vec<_>>().join(", "), amps: parts.iter().map(|p| p.1).sum(),
            nominal: told.get(&net).copied().or_else(|| named_volts(name)), parts, done, back: ends.remove(&net).or_else(|| v.back(net, &src)), lift: HashMap::new(), unknown: vec![] });
    }
    let grounds = way_back(v, s, &mut solved);
    let mut results: Vec<String> = vec![];
    // the supply that loses the largest part of its voltage names the note
    let mut worst: Option<(f64, String)> = None;
    for x in &solved {
        let (name, from, all, nominal) = (&b.nets[x.net], &x.from, &x.all, x.nominal);
        let ground = x.back.as_ref().map_or("", |g| leaf(&b.nets[g.0]));
        // each part by the worst of its pins, and what its ground is lifted by
        let lift = |r: &str| x.lift.get(r).copied().unwrap_or(0.0);
        let mut lost: Vec<(f64, &str, usize)> = x.parts.iter().filter_map(|(r, _, pins)| pins.iter().map(|i| (x.done.lost.get(&b.pads[*i].pad).copied().unwrap_or(0.0) + lift(r), *r, *i)).max_by(|a, b| a.0.total_cmp(&b.0).then(b.2.cmp(&a.2)))).collect();
        lost.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        let left = |(d, r, _): &(f64, &str, usize)| { let g = lift(r) * 1e3; let g = if g.abs() < 0.5 || g.abs() < d * 1e2 { String::new() } else { format!(", {g:.0} in {ground}") };
            match nominal { Some(u) => format!("{r} {:.3} V (-{:.0} mV{g})", u - d, d * 1e3), None => format!("{r} -{:.0} mV{g}", d * 1e3) } };
        let blind = if x.back.is_none() { format!("; the way back through ground is not counted: say where it ends with `source {} {} REF.PAD`", v.said(x.net), from.split([',', ' ']).next().unwrap_or("")) }
            else if x.unknown.is_empty() { String::new() } else { format!("; the way back is not known for {}", some(&x.unknown.iter().map(|r| r.to_string()).collect::<Vec<_>>(), 6)) };
        if let (Some(u), Some((d, r, _))) = (nominal, lost.first()) { if worst.as_ref().is_none_or(|w| d / u > w.0) { worst = Some((d / u, format!("{}: {:.3} V at {r}, {} lost", leaf(name), u - d, volts(*d)))) } }
        results.push(format!("{} from {from}: {}{}{blind}", leaf(name), some(&lost.iter().map(left).collect::<Vec<_>>(), 4), x.done.hot.first().filter(|h| h.rise >= WARM).map_or(String::new(), |h| format!("; warmest copper +{:.0} °C at {}", h.rise, place(h.at)))));
        out.figures.extend(lost.iter().map(|(d, r, _)| Figure { unit: Unit::Lost, name: format!("{} at {r}", leaf(name)), value: *d, want: None, spread: None }));
        let limit = nominal.map_or(LOST, |u| u * f(s.drop) / 100.0);
        let low: Vec<_> = lost.iter().filter(|l| l.0 > limit).copied().collect();
        if let Some((d, r, pin)) = low.first().copied().filter(|_| s.on("drop", &[name])) {
            let p = &b.pads[pin];
            let where_ = ["tracks", "vias", "zones"].iter().zip(x.done.share).filter(|(_, x)| *x >= 0.05).map(|(w, x)| format!("{:.0} % in {w}", x * 100.0)).collect::<Vec<_>>().join(", ");
            let g = lift(r);
            let split = if g < 0.0005 { format!("The loss is {where_}.") } else { format!("Of it {} is on the way back, in {ground}. The loss in {} is {where_}.", volts(g), leaf(name)) };
            let cure = if g > d / 2.0 { format!("Give {r} a wider way back to {ground} at the source: a filled zone, more vias, a wider track") } else { "Widen the tracks on the way, add vias in parallel or carry the supply on a filled zone".to_string() };
            out.findings.push(warn("supply_drop", format!("{}: {} lost before {r}", leaf(name), volts(d)),
                format!("{} {} of {name} is lost in the copper between {from} and {}, with {all} drawn at once; the limit is {}. {split}{}",
                    match nominal { Some(u) => format!("{r} is left with {:.2} V:", u - d), None => format!("{r}:") }, match nominal { Some(u) => format!("{} ({:.1} %)", volts(d), d / u * 100.0), None => volts(d) }, p.name,
                    match nominal { Some(_) => format!("{} ({} %)", volts(limit), f(s.drop)), None => format!("{}, for a supply whose voltage is not known", volts(limit)) },
                    if low.len() > 1 { format!(" Also: {}.", some(&low[1..].iter().map(left).collect::<Vec<_>>(), 5)) } else { String::new() }),
                vec![Anchor { reference: r.to_string(), pin: p.name.clone(), net: name.clone(), ..anchor(format!("supply {name} drop"), p.centre) }],
                format!("{cure}. {}", if nominal.is_some() { "If the parts take less voltage, set `limit drop PERCENT` in the board's .kicad_formal file".to_string() } else { format!("Say the voltage with `voltage {} VOLTS` in the board's .kicad_formal file", v.said(x.net)) })));
        }
        warm(b, s, x.net, &x.done.hot, &format!("Drawn at once: {all}"), out);
    }
    for (net, hot, by) in &grounds {
        if let Some(h) = hot.first().filter(|h| h.rise >= WARM) { results.push(format!("{}: warmest copper +{:.0} °C at {}", leaf(&b.nets[*net]), h.rise, place(h.at))) }
        warm(b, s, *net, hot, &format!("Coming back at once: {by}"), out);
    }
    if !results.is_empty() { out.findings.push(note("supply_voltages", "info", worst.as_ref().map_or("Voltage lost on the way to the parts", |w| &w.1), format!("{}.", results.join(".\n")), "")) }
}
/// The supplies once more with as little copper as the fab may leave: what is only then too much, and the most each loses.
fn at_worst(b: &Pcb, s: &Settings, out: &mut Report) {
    if s.loads.is_empty() || !s.on("tolerance", &[]) { return }
    let (mut v, mut r) = (View::new(b), Report::default());
    v.left = Left { least: Some(s.tol.track()) };
    supply(&mut v, s, &mut r, &mut vec![]);
    if b.clock.spent() { return }
    let (last, um) = (b.layers.len() - 1, |l: usize| v.left.copper(b, l) * 1e3);
    let inner = (1..last).map(um).min_by(f64::total_cmp).map_or(String::new(), |t| format!(" outside and {t:.0} µm inside"));
    let less = format!("tracks {:.0} % narrower (wide ones 0.1 mm), copper {:.0} µm thick{inner}, and {:.0} µm on the walls of vias", s.tol.track() * 100.0, um(0).min(um(last)), v.left.wall() * 1e3);
    // of each supply the part that loses the most
    let mut seen = BTreeSet::new();
    let most: Vec<String> = r.figures.iter().filter(|x| x.unit == Unit::Lost && seen.insert(x.name.split(" at ").next().unwrap_or("").to_string())).map(|x| format!("{} {}", x.name, x.amount())).collect();
    if let Some(x) = out.findings.iter_mut().find(|x| x.rule == "supply_voltages" && !most.is_empty()) { x.detail += &format!("\nLost at worst, with as little copper as the fab may leave: {}.", some(&most, 8)) }
    let known: BTreeSet<(String, String)> = out.findings.iter().filter_map(|x| Some((x.rule.clone(), x.anchors.first()?.net.clone()))).collect();
    for mut x in r.findings {
        if b.clock.spent() { return }
        let Some(net) = x.anchors.first().map(|a| a.net.clone()).filter(|n| x.severity == "warning" && !known.contains(&(x.rule.clone(), n.clone())) && s.on("tolerance", &[n])) else { continue };
        x.rule += "_worst"; x.title += " at worst";
        x.detail = format!("By the drawing this is within the limit; with {less}, it is not. {}", x.detail);
        x.fix += &format!(". `auto off tolerance {}` in the board's .kicad_formal file ends the warnings about what the fab may leave", b.net(&net).map_or(net.clone(), |n| v.said(n)));
        out.findings.push(x);
    }
}
/// The net with the warm places of its zones among its tracks and vias, when anybody asks how warm it is.
fn with_zones(c: &Copper, s: &Settings, net: &str, mut done: Solved) -> Solved {
    if !s.on("heat", &[net]) { return done }
    done.hot.extend(c.zones(&done, WARM));
    done.hot.sort_by(|a, b| b.rise.total_cmp(&a.rise).then(a.at.cmp(&b.at)));
    done
}
/// The loads' currents on their way back, each ground net solved with those of all its supplies: they share its copper. A regulator
/// takes back what its loads drew and sends on what it draws itself, so only the rest passes on from it. Fills each supply's `lift`;
/// answers each ground net's tracks and vias from the warmest, and whose current they carry.
fn way_back(v: &mut View, s: &Settings, solved: &mut [Fed]) -> Vec<(usize, Vec<Hot>, String)> {
    let b = v.b;
    let nets: BTreeSet<usize> = solved.iter().filter_map(|x| x.back.as_ref().map(|g| g.0)).collect();
    let mut out = vec![];
    for net in nets {
        let id = |i: usize| b.pads[i].pad;
        let mut of: Vec<usize> = (0..solved.len()).filter(|k| solved[*k].back.as_ref().is_some_and(|g| g.0 == net)).collect();
        // the largest supply's end is the place all is measured from
        of.sort_by(|a, b| solved[*b].amps.total_cmp(&solved[*a].amps).then(a.cmp(b)));
        let ends = |x: &Fed| x.back.as_ref().map(|g| g.1.clone()).unwrap_or_default();
        let held: Vec<usize> = ends(&solved[of[0]]).into_iter().map(id).collect();
        let copper = Copper::new(b, net, v.left);
        let reached = copper.reached(&held);
        let joined = |i: usize| reached.binary_search(&id(i)).is_ok();
        let (mut draws, mut ways): (Vec<(usize, f64)>, Vec<(usize, &str, Vec<usize>)>) = (vec![], vec![]);
        for k in of {
            let x = &mut solved[k];
            let end: Vec<usize> = ends(x).into_iter().filter(|i| joined(*i)).collect();
            let from: BTreeSet<usize> = end.iter().map(|i| b.pads[*i].part).collect();
            for (r, a, pins) in &x.parts {
                let part = b.pads[pins[0]].part;
                if from.contains(&part) { continue } // it feeds itself
                let pads: Vec<usize> = v.grounds(part, net).into_iter().filter(|i| joined(*i)).collect();
                if pads.is_empty() || end.is_empty() { x.unknown.push(*r); continue }
                draws.extend(pads.iter().map(|i| (id(*i), a / pads.len() as f64)));
                draws.extend(end.iter().map(|i| (id(*i), -a / end.len() as f64)));
                ways.push((k, *r, pads));
            }
        }
        if ways.is_empty() { continue }
        let Some(done) = copper.solve(&held, &draws).map(|d| with_zones(&copper, s, &b.nets[net], d)) else { v.skipped.push(format!("{}: its currents could not be solved", leaf(&b.nets[net]))); for (k, r, _) in ways { solved[k].unknown.push(r) } continue };
        let at = |i: usize| done.lost.get(&id(i)).copied().unwrap_or(0.0);
        for (k, r, pads) in &ways {
            let x = &mut solved[*k];
            let end: Vec<f64> = ends(x).into_iter().filter(|i| joined(*i)).map(at).collect();
            x.lift.insert(*r, pads.iter().map(|i| at(*i)).fold(f64::MIN, f64::max) - end.iter().sum::<f64>() / end.len() as f64);
        }
        let mut by: Vec<String> = vec![];
        for (k, x) in solved.iter().enumerate() { let a: f64 = x.parts.iter().filter(|p| ways.iter().any(|w| w.0 == k && w.1 == p.0)).map(|p| p.1).sum(); if a > 0.0 { by.push(format!("{} {}", leaf(&b.nets[x.net]), amps(a))) } }
        out.push((net, done.hot, by.join(", ")));
    }
    out
}
/// The warning for a net's copper that runs too warm.
fn warm(b: &Pcb, s: &Settings, net: usize, hot: &[Hot], all: &str, out: &mut Report) {
    let (name, most) = (&b.nets[net], f(s.heat));
    if !s.on("heat", &[name]) { return }
    let over: Vec<_> = hot.iter().filter(|h| h.rise > most).collect();
    let Some(h) = over.first() else { return };
    let (what, cure) = if h.via { (format!("The via near {} ({:.2} mm hole)", place(h.at), h.width), { let n = (h.amps / ampacity(h.section, true, most)).ceil(); format!("needs {n:.0} such vias side by side") }) }
        else if h.zone { (format!("The zone on {}, {:.2} mm wide near {},", b.layers[h.layer], h.width, place(h.at)), format!("needs it about {:.1} mm wide there", h.width * (h.rise / most).powf(0.44 / 0.725))) }
        else { let inner = h.layer > 0 && h.layer + 1 < b.layers.len(); (format!("The {:.2} mm track on {} near {}", h.width, b.layers[h.layer], place(h.at)), format!("needs a track {:.2} mm wide", h.width * (h.amps / ampacity(h.section, inner, most)).powf(1.0 / 0.725))) };
    // what other places, each once: a track is in pieces
    let mut seen = BTreeSet::from([(h.via, h.at, h.width.to_bits())]);
    let rest: Vec<String> = over[1..].iter().filter(|h| seen.insert((h.via, h.at, h.width.to_bits()))).map(|h| if h.via { format!("a via at {}", place(h.at)) } else if h.zone { format!("the zone on {}, {:.2} mm wide near {}", b.layers[h.layer], h.width, place(h.at)) } else { format!("{:.2} mm on {} near {}", h.width, b.layers[h.layer], place(h.at)) }).collect();
    out.findings.push(warn("supply_heat", format!("{}: copper {:.0} °C over the board", leaf(name), h.rise),
        format!("{what} carries {}, which warms it by about {:.0} °C; the limit is {} °C. That current {cure}. {all}.{}", amps(h.amps), h.rise, most, if rest.is_empty() { String::new() } else { format!(" Also over: {}.", some(&rest, 4)) }),
        vec![Anchor { net: name.clone(), layer: if h.via { String::new() } else { b.layers[h.layer].clone() }, ..anchor(format!("supply {name} heat"), h.at) }],
        if h.zone { "Move what cuts into the zone there, or carry the current on another layer as well" } else { "Widen the track, add vias in parallel, or carry the current on a filled zone there" }.into()));
}
/// A finding of no one place. There is one of a rule, and its title may say a figure: its id is the rule's.
pub(super) fn note(rule: &str, sev: &str, title: &str, detail: String, fix: &str) -> Finding { Finding { id: format!("{SOURCE}:{rule}"), source: SOURCE.into(), severity: sev.into(), rule: rule.into(), title: title.into(), detail, fix: fix.into(), ..Default::default() } }

/// In place of a report, when the checks failed on a board.
pub fn stopped() -> Report { Report { findings: vec![note("stopped", "warning", "The board checks stopped on an error", "Something in this board file is more than Backplane can work through, so none of its board checks are done. DRC's results stand.".into(), "Report it with the board file, if it can be shared")], ..Default::default() } }
pub const UNREADABLE: &str = "unreadable";
/// In place of a report, for a board file that is there and cannot be read: `held` by another program, or damaged.
pub fn unreadable(held: bool) -> Report {
    let (why, fix) = if held { ("Another program holds the file, so none of its board checks are done. They run by themselves once it lets go.", "If this stays, close the program that holds the file, or correct who may read it") }
        else { ("The file is damaged or cut short, so none of its board checks are done. KiCad may still open it.", "Open the board in KiCad and save it, which writes the file anew. If KiCad cannot open it either, go back to an older copy") };
    Report { findings: vec![note(UNREADABLE, "warning", "The board file cannot be read", why.into(), fix)], ..Default::default() }
}
/// The rules file is there and cannot be read.
pub fn unread(why: &str) -> Finding { note("rules", "warning", "The .kicad_formal file cannot be read", format!("{why}. The checks ran without it."), "Close the program that holds the file, or correct who may read it") }

/// A board checked against what it says about itself and `text`, its rules file ("" without one).
#[cfg(test)]
pub fn check(b: &Pcb, text: &str) -> Report { check_for(b, text, None) }
/// What the copper does, by the board's stackup.
fn copper(v: &mut View, s: &Settings, pairs: &[Pair], held: bool, out: &mut Report, errs: &mut Vec<String>, left: &mut Vec<&'static str>) -> Vec<Line> {
    let mut all = vec![];
    step(v, out, "impedance", left, |v, out| all = lines(v, s, pairs, held, out, errs));
    step(v, out, "crosstalk", left, |v, out| super::crosstalk::check(v, s, out, errs));
    step(v, out, "supplies", left, |v, out| supply(v, s, out, errs));
    all
}
/// One check. What it found when the time ran out is of a part of the board: it is dropped, and the check is one of those `left`.
fn step(v: &mut View, out: &mut Report, name: &'static str, left: &mut Vec<&'static str>, work: impl FnOnce(&mut View, &mut Report)) {
    let (findings, checked, figures, skipped) = (out.findings.len(), out.checked.clone(), out.figures.len(), v.skipped.len());
    if !v.b.clock.spent() { work(v, out) }
    if !v.b.clock.spent() { return }
    out.findings.truncate(findings); out.checked = checked; out.figures.truncate(figures); v.skipped.truncate(skipped);
    if !left.contains(&name) { left.push(name) }
}
/// `auto off CHECK NAME` with the name written whole, as `Settings::on` looks for it: a part's, or a net's.
fn whole(v: &View, s: &mut Settings, errs: &mut Vec<String>) {
    s.off = std::mem::take(&mut s.off).into_iter().flat_map(|(k, n)| {
        if n.is_empty() { return vec![(k, n)] }
        let mut all: Vec<String> = v.net(&n).map(|i| v.b.nets[i].clone()).into_iter().collect();
        if v.b.refs.contains(&n) { all.push(n.clone()) }
        if all.is_empty() { let m: Vec<String> = v.b.nets.iter().filter(|x| called(x, &n)).cloned().collect();
            errs.push(if m.len() > 1 { format!("auto off {k} {n}: which of {}? Write its whole name", some(&m, 4)) } else { format!("auto off {k} {n}: no part or net is called so") }) }
        all.into_iter().map(|n| (k.clone(), n)).collect()
    }).collect();
}
/// What the file does not say, or says so that the checks cannot read it: what they leave out for it.
fn gaps(v: &View) -> Vec<String> {
    let b = v.b;
    let mut out = vec![];
    if b.odd > 0 { out.push(format!("{} place{} in the file lie{} farther out than a board can be (1.8 m)", b.odd, if b.odd == 1 { "" } else { "s" }, if b.odd == 1 { "s" } else { "" })) }
    if !b.unfilled.is_empty() { let mut z = b.unfilled.clone(); z.sort(); z.dedup(); out.push(format!("zones with no copper in the file: {}. If they should have some, fill them in KiCad (B) and save", some(&z, 6))) }
    let nets = |i: usize| b.pads.iter().enumerate().filter(|(k, p)| p.part == i && v.net_of(*k) != 0).count();
    if b.pads.iter().all(|p| p.kind.is_empty()) && (0..b.refs.len()).any(|i| letters(&b.refs[i]) == "U" && nets(i) > 2) {
        out.push("supply pins and converters: the board does not say what its pins are (KiCad 5 did not write it). In KiCad 6 or newer, run Update PCB from Schematic and save".into())
    }
    // (logos and holes share "REF**")
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for i in 0..b.refs.len() { if !b.refs[i].is_empty() && !b.refs[i].contains('*') { *seen.entry(&b.refs[i]).or_default() += 1 } }
    let twice: Vec<String> = seen.iter().filter(|x| *x.1 > 1 && (0..b.refs.len()).filter(|i| b.refs[*i] == *x.0).all(|i| nets(i) > 1)).map(|x| x.0.to_string()).collect();
    if !twice.is_empty() { out.push(format!("parts with the same reference are taken for one: {}", some(&twice, 6))) }
    out
}
/// What the way back of a signal's current is checked for. A switching node's is its converter's loop, which `loop` looks at.
fn way(v: &mut View, s: &Settings, rim: &[(Pt, Pt)], x: &Route, names: &[&str], out: &mut Report) {
    if !x.switch && s.on("return", names) { return_path(v, s, x, out) }
    if !x.switch && s.on("stitch", names) { let said = stitch(v, s, x, out); v.skipped.extend(said) }
    if s.on("edge", names) && (v.b.stacked || v.b.layers.len() == 2) { super::emc::edge(v, s, rim, x, out) }
}
/// Fast nets that are no pair: clocks, switching nodes, and what a person calls noisy (and not what they call quiet).
fn singles(v: &View, s: &Settings, pairs: &[Pair]) -> Vec<Route> {
    let of = super::crosstalk::by_part(v);
    let told: Vec<usize> = s.noisy.iter().filter_map(|(n, _)| v.net(n)).collect();
    let quiet: Vec<usize> = s.quiet.iter().filter_map(|n| v.net(n)).collect();
    (1..v.b.nets.len()).filter(|n| !quiet.contains(n) && !pairs.iter().any(|p| p.p == *n || p.n == *n)).filter_map(|n| {
        let switch = super::crosstalk::switching(v, n, &of);
        (switch || told.contains(&n) || super::crosstalk::clock(v, n)).then(|| Route { nets: vec![n], name: leaf(&v.b.nets[n]).to_string(), switch })
    }).collect()
}
/// The same, with the board held against the builds of the fab that makes it.
pub fn check_for(b: &Pcb, text: &str, fab: Option<&Fab>) -> Report {
    let (mut s, mut errs) = Settings::read(text);
    s.tol = s.tol.with(fab, b.layers.len());
    let mut out = Report::default();
    if s.off.iter().any(|(k, _)| k.is_empty()) { return out }
    let fab = fab.filter(|_| s.on("stackup", &[]));
    let made = fab.and_then(|x| Made::of(b, x));
    // the build that is not taken, to hold the figures against
    let (b, other) = match &made { Some(m) => match &m.board { Some(c) if m.taken => (c, Some(b)), c => (b, c.as_ref()) }, None => (b, None) };
    let mut v = View::new(b);
    whole(&v, &mut s, &mut errs);
    let s = s;
    // checks the time ran out for
    let mut left: Vec<&'static str> = vec![];
    // a zone with no copper in the file: every check through a plane would be of a board that is not there
    let poured = !b.model.board.fills.is_empty() || b.unfilled.is_empty();
    if poured {
        step(&mut v, &mut out, "decoupling", &mut left, |v, out| decap(v, &s, out));
        let pairs = v.pairs();
        let rim = super::emc::rim(b);
        for pair in &pairs { step(&mut v, &mut out, "fast signals", &mut left, |v, out| {
            let names = [b.nets[pair.p].as_str(), b.nets[pair.n].as_str()];
            out.checked.pairs += 1;
            way(v, &s, &rim, &Route::of(pair), &names, out);
            if s.on("skew", &names) { skew(v, &s, pair, out) }
        }) }
        for x in singles(&v, &s, &pairs) { step(&mut v, &mut out, "fast signals", &mut left, |v, out| {
            let name = b.nets[x.nets[0]].as_str();
            out.checked.fast += 1;
            way(v, &s, &rim, &x, &[name], out);
        }) }
        // how deep the planes lie is what the edge is judged by
        if !b.stacked && b.layers.len() > 2 && s.on("edge", &[]) && !rim.is_empty() && out.checked.pairs + out.checked.fast > 0 { v.skipped.push("edge: the board file has no stackup (File, Board Setup, Physical Stackup)".into()) }
        step(&mut v, &mut out, "switching loops", &mut left, |v, out| super::emc::loops(v, &s, out));
        let all = copper(&mut v, &s, &pairs, made.is_some(), &mut out, &mut errs, &mut left);
        if let (Some(x), None) = (fab, &made) { if b.layers.len() > 2 && !out.figures.is_empty() { v.skipped.push(format!("stackup: no published one of the fab ({}) for {} layers and {:.1} mm is known here", x.id, b.layers.len(), f(b.thickness))) } }
        if let Some(m) = &made { step(&mut v, &mut out, "the fab's stackup", &mut left, |_, out| {
            let run = |c: &Pcb| { let mut r = Report::default(); let all = copper(&mut View::new(c), &s, &pairs, true, &mut r, &mut vec![], &mut vec![]); (r, all) };
            let alt = other.filter(|c| (c.stacked || c.layers.len() == 2) && !out.figures.is_empty()).map(|c| run(c));
            // a build of the fab's that the tracks are right for, when they are not for the one it would be
            let right = |c: &Pcb| { let mut r = Report::default(); let l = lines(&mut View::new(c), &s, &pairs, true, &mut r, &mut vec![]); (!l.iter().any(|x| x.bad)).then_some(r.figures) };
            let (at, by) = match &alt { Some((_, l)) if !m.taken && !m.is_own() => (other.unwrap_or(b), l), _ => (b, &all) };
            let better = m.better(at, by, f(s.ohms), &right);
            // (the findings there are are changed in place, so not when they would be thrown away)
            if b.clock.spent() { return }
            m.say(out, alt.as_ref().map(|a| &a.0));
            if let Some(t) = better { let to = if m.taken || m.is_own() { "impedance" } else { "stackup" }; for x in out.findings.iter_mut().filter(|x| x.rule == to) { x.fix = format!("{t}. Or: {}", x.fix) } }
        }) }
        step(&mut v, &mut out, "tolerances of the supplies", &mut left, |_, out| at_worst(b, &s, out));
        v.skipped.extend(gaps(&v));
    } else { v.skipped.push("the zones are not filled: fill them in KiCad (B) and save".into()) }
    if poured && s.loads.is_empty() {
        // a supply that feeds parts can be checked once the currents are known, and where it comes from when that cannot be told
        let (made, unfed): (Vec<usize>, Vec<usize>) = (1..b.nets.len()).filter(|n| v.supply[*n] && s.on("supply", &[&b.nets[*n]]))
            .filter(|n| v.pads[*n].iter().any(|i| b.pads[*i].kind.starts_with("power_in") && !v.passes_on(*i)))
            .partition(|n| !v.feed(*n).is_empty() || s.sources.iter().any(|(m, _, _)| v.net(m) == Some(*n)));
        let names = |l: &[usize]| some(&l.iter().map(|n| leaf(&b.nets[*n]).to_string()).collect::<Vec<_>>(), 8);
        if !made.is_empty() || !unfed.is_empty() {
            let both = names(&[made, unfed.clone()].concat());
            let ask = if unfed.is_empty() { String::new() } else { format!(" It is not clear what feeds {}: that needs a `source` line too.", names(&unfed)) };
            out.findings.push(note("supply_currents", "info", "Voltage drop and heat need currents", format!("Supplies: {both}. With the current each part draws, the voltage left at each part and the heating of tracks and vias are worked out.{ask}"),
                &format!("Add a line `load REF NET MA` for each part that draws from a supply, with its maximum supply current from the datasheet, to the .kicad_formal file beside the board (same name as the .kicad_pcb).{} `auto off supply` ends this note", if unfed.is_empty() { "" } else { " Say where a supply comes in, and where its current goes back to ground, with `source NET REF.PAD GROUND.PAD`." })))
        }
    }
    if !errs.is_empty() { out.findings.push(note("rules", "warning", "Lines of the .kicad_formal file are not used", errs.join("; "), "Correct the lines: `load REF NET MA`, `source NET REF.PAD GROUND.PAD`, `voltage NET VOLTS`, `impedance NET OHMS`, `noisy NET VOLTS`, `quiet NET`, `limit decap|return|stitch|edge|loop|skew MM`, `limit drop|impedance PERCENT`, `limit heat DEGREES`, `limit crosstalk MV`, `tolerance track|laminate|er PERCENT`, `auto off CHECK NAME`")) }
    v.skipped.sort(); v.skipped.dedup();
    if !v.skipped.is_empty() { out.findings.push(note("not_checked", "info", "Not everything could be checked", format!("{}.", some(&v.skipped, 8)), "")) }
    if !left.is_empty() { out.findings.push(note("not_finished", "warning", "The board checks were not finished", format!("They took too long on this board and were ended. Not checked: {}.", left.join(", ")), "Name the checks this board can do without with `auto off CHECK` in its .kicad_formal file: decap, return, stitch, edge, loop, skew, impedance, crosstalk, supply, tolerance, stackup. The others then have more time")) }
    // names as KiCad shows them; the anchors keep the files' own, which find the net
    for x in &mut out.findings { for t in [&mut x.title, &mut x.detail, &mut x.fix] { if t.contains("{slash}") { *t = plain(t) } } }
    // (a list of rows has room for so much: a board with a hundred pairs, a name of a thousand letters)
    for x in &mut out.findings { for (t, most) in [(&mut x.title, 240), (&mut x.detail, 4000), (&mut x.fix, 2000)] { if let Some((i, _)) = t.char_indices().nth(most) { let i = if most > 1000 { t[..i].rfind('\n').filter(|k| *k > i / 2).unwrap_or(i) } else { i }; t.truncate(i); t.push_str(" ...") } } }
    out
}
