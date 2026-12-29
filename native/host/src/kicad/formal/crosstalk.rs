//! What noisy copper puts on a sensitive track beside, over or under it. Noisy: the side of a converter's coil that switches, clocks
//! and PWM. Sensitive: the feedback and compensation pins of regulators, crystals and analog inputs. Such a track is held by little
//! (a divider's kilohms, a crystal), so a fast step next to it moves it by the capacitance between the two over all its own: the
//! edge's speed and the length do not come into it otherwise. Both come from the field in cuts across the track (`impedance.rs`).
//! A sensitive net with a capacitor to ground or a supply is held by that, and left out; so is one an output drives. Which nets are
//! which is read from the parts, pin names and net names; `noisy` and `quiet` lines add others.
use super::derive::{anchor, f, inside, leaf, letters, named_volts, note, place, some, stack, tidy, warn, Figure, Report, Settings, Unit, View};
use super::geom::{dist2, Pt, Rect};
use super::impedance::{capacitance, Cut, Stack};
use super::interval::isqrt;
use super::super::findings::Anchor;
use super::Z;
use std::collections::{BTreeMap, HashMap};

/// How far apart along a track the cuts are, and how far from it other copper is looked for (mm).
const EVERY: f64 = 0.25;
const REACH: f64 = 5.0;
/// The most different cuts to work out for a board.
const MOST: usize = 2000;
/// What a pin adds to a net's capacitance, and the load capacitor of a crystal's side (pF): low values, which err to more noise.
const PIN: f64 = 5.0;
const LOAD: f64 = 10.0;
/// The swing of a clock, and of a switching node when no voltage is known at its converter (V).
const LOGIC: f64 = 3.3;
const SWITCH: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Quiet { Feedback, Crystal, Analog, Told }
/// The words of a name, digits and signs at their end aside: "Net-(U16-FB)" has FB last.
pub(super) fn words(name: &str) -> Vec<String> { name.to_ascii_uppercase().split(|c: char| !c.is_ascii_alphanumeric()).map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()).filter(|w| !w.is_empty()).collect() }
fn is_clock(name: &str) -> bool {
    let ws = words(name);
    // (what switches a clock on, chooses or asks for one stands still)
    let still = |w: &str| ["EN", "ENA", "ENABLE", "OE", "SEL", "SELECT", "REQ", "DET", "GATE", "CTRL", "CFG", "MODE", "DIV", "OK", "GOOD", "FAULT", "LOCK", "RST", "RESET", "BIAS", "FILT", "FILTER"].contains(&w) || w.contains("CLKREQ") || w.contains("CLKEN");
    if ws.iter().any(|w| still(w)) { return false }
    // (a debugger's clock stands still in use)
    ws.iter().any(|w| (["CLK", "SCK", "CLOCK", "CLKOUT", "CLKIN", "PWM"].iter().any(|k| w.ends_with(k)) || w.starts_with("PWM")) && !["SWCLK", "SWDCLK", "TCLK", "DSCLK"].iter().any(|k| w.ends_with(k)))
}
fn is_switch(pin: &str) -> bool { matches!(words(pin).join("_").as_str(), "L" | "OUT" | "VOUT" | "DRAIN") || only_switch(pin) }
/// A name only a switch pin has: some symbols call it a supply pin.
pub(super) fn only_switch(pin: &str) -> bool { matches!(words(pin).join("_").as_str(), "SW" | "LX" | "PH" | "PHASE" | "VSW" | "SWN" | "SWITCH") }
/// What a regulator's or converter's pin is by its name; "RT/CLK" too, as nothing else is called so.
fn sensitive(pin: &str) -> Option<Quiet> {
    let one = |p: &str| match p.trim_end_matches(['+', '-']).trim_end_matches(|c: char| c.is_ascii_digit()) {
        "FB" | "VFB" | "COMP" | "VC" | "ITH" | "RT" | "RSET" | "ISET" | "ILIM" | "VSENSE" | "VSNS" => Some(Quiet::Feedback), "AIN" | "ADC" | "VREF" | "AREF" => Some(Quiet::Analog), _ => None };
    let up = pin.to_ascii_uppercase();
    // (older boards have the pin's number after its name: "FB+_2")
    let up = match up.rsplit_once('_') { Some((n, d)) if !n.is_empty() && d.bytes().all(|c| c.is_ascii_digit()) => n.to_string(), _ => up };
    match one(&up) { Some(q) => Some(q), None => up.split('/').find_map(one).filter(|q| *q == Quiet::Feedback && up.matches('/').count() == 1) }
}
fn is_analog(net: &str) -> bool { let ws = words(net); ws.iter().any(|w| w == "ANALOG") || ws.last().is_some_and(|w| matches!(w.as_str(), "AIN" | "ADC" | "VREF" | "AREF")) }
/// A net KiCad named after a pin ("Net-(U16-FB)"): the pin says what it is.
fn unnamed(net: &str) -> bool { net.starts_with("Net-(") }

struct Loud { net: usize, volts: f64, /* the voltage is a guess */ guess: bool, what: &'static str }
/// (An oscillator is called so too, but takes a supply and drives its clock.)
fn is_crystal(v: &View, pad: usize) -> bool { let lib = &v.b.libs[v.b.pads[pad].part]; (letters(v.part(pad)) == "Y" || lib.starts_with("Crystal")) && !v.chip(pad) }
/// The board's pads by their part.
pub(super) fn by_part(v: &View) -> HashMap<usize, Vec<usize>> { let mut of: HashMap<usize, Vec<usize>> = HashMap::new(); for (i, p) in v.b.pads.iter().enumerate() { of.entry(p.part).or_default().push(i) } of }
/// Whether a net is a clock or PWM by its name, or, unnamed, by a pin's.
fn ticks(v: &View, net: usize) -> bool {
    let name = &v.b.nets[net];
    if !unnamed(name) { return is_clock(leaf(name)) }
    v.pads[net].iter().filter(|i| v.chip(**i)).any(|i| { let p = &v.b.pads[*i].what; is_clock(p) && !p.contains('/') })
}
/// A clock that runs while the board does; PWM is left out: its edges are as fast, but too few to a second to matter from afar.
pub(super) fn clock(v: &View, net: usize) -> bool {
    let pwm = |n: &str| words(n).iter().any(|w| w.contains("PWM"));
    !v.ground[net] && !v.supply[net] && ticks(v, net) && !pwm(leaf(&v.b.nets[net])) && !v.pads[net].iter().any(|i| is_crystal(v, *i) || pwm(&v.b.pads[*i].what))
}
/// Whether a capacitor joins the net to ground or a supply.
fn held(v: &View, net: usize, of: &HashMap<usize, Vec<usize>>) -> bool {
    v.pads[net].iter().any(|i| letters(v.part(*i)) == "C" && of[&v.b.pads[*i].part].iter().any(|k| { let n = v.net_of(*k); n != net && (v.ground[n] || (v.supply[n] && !switching(v, n, of))) }))
}
/// The side of a converter's coil that switches: the coil and the chip's switch pin meet there, and no capacitor to ground.
pub(super) fn switching(v: &View, net: usize, of: &HashMap<usize, Vec<usize>>) -> bool {
    let b = v.b;
    let chip = |i: usize| v.chip(i) && is_switch(&b.pads[i].what) && (!b.pads[i].kind.starts_with("power_in") || only_switch(&b.pads[i].what));
    !v.ground[net] && v.pads[net].iter().any(|i| chip(*i))
        && v.pads[net].iter().any(|i| letters(v.part(*i)) == "L" && of[&b.pads[*i].part].iter().any(|k| { let n = v.net_of(*k); n != net && n != 0 }))
        && !v.pads[net].iter().any(|i| letters(v.part(*i)) == "C" && of[&b.pads[*i].part].iter().any(|k| v.ground[v.net_of(*k)]))
}

/// The copper on a line across the board: by layer, where along the line each net has some. `at` gives a point's place along the line
/// and its distance from it (mm).
fn across(v: &View, c: Pt, at: &dyn Fn(Pt) -> (f64, f64), not: usize) -> Vec<Vec<(usize, (f64, f64))>> {
    let bd = &v.b.model.board;
    let mut out = vec![vec![]; v.b.layers.len()];
    let far = (REACH * 1e6) as Z;
    let near = |x0: Z, x1: Z, y0: Z, y1: Z| x0 - far <= c.x && c.x <= x1 + far && y0 - far <= c.y && c.y <= y1 + far;
    let round = |p: Pt, r: f64| { let (x, y) = at(p); (y.abs() < r).then(|| { let h = (r * r - y * y).sqrt(); (x - h, x + h) }) };
    for t in v.b.raw_tracks.iter().filter(|t| t.net != not) {
        if !near(t.a.x.min(t.b.x) - t.w, t.a.x.max(t.b.x) + t.w, t.a.y.min(t.b.y) - t.w, t.a.y.max(t.b.y) + t.w) { continue }
        let (l, r) = (isqrt(dist2(t.a, t.b)).unwrap_or(0).max(1), t.w / 2);
        let s = Pt { x: -(t.b.y - t.a.y) * r / l, y: (t.b.x - t.a.x) * r / l };
        let mut runs = vec![];
        inside(&[Pt { x: t.a.x + s.x, y: t.a.y + s.y }, Pt { x: t.b.x + s.x, y: t.b.y + s.y }, Pt { x: t.b.x - s.x, y: t.b.y - s.y }, Pt { x: t.a.x - s.x, y: t.a.y - s.y }], at, &mut runs);
        runs.extend([t.a, t.b].into_iter().filter_map(|p| round(p, f(r))));
        out[t.layer].extend(runs.into_iter().map(|i| (t.net, i)));
    }
    for x in bd.vias.iter().filter(|x| x.net != not && near(x.c.x, x.c.x, x.c.y, x.c.y)) { if let Some(i) = round(x.c, f(x.dia / 2)) { for l in x.l0..=x.l1 { out[l].push((x.net, i)) } } }
    let corners = |r: &Rect| { let [a, b, c, d] = r.corners(); [a, b, d, c] };
    for p in bd.pads.iter().filter(|p| p.net != not && near(p.r.x0, p.r.x1, p.r.y0, p.r.y1)) { let mut runs = vec![]; inside(&corners(&p.r), at, &mut runs); for l in p.l0..=p.l1 { out[l].extend(runs.iter().map(|i| (p.net, *i))) } }
    for fill in bd.fills.iter().filter(|x| x.net != not) {
        let mut runs = vec![]; inside(&fill.poly, at, &mut runs);
        out[fill.layer].extend(runs.into_iter().map(|i| (fill.net, i)));
    }
    out
}

/// A piece of a sensitive track, the cut across it, and the noisy nets in the cut with their copper.
struct Piece { len: f64, at: Pt, cut: Cut, loud: Vec<(usize, Vec<Vec<(f64, f64)>>)> }
type Known = HashMap<Vec<i64>, Option<(f64, Vec<f64>)>>;
fn key(p: &Piece) -> Vec<i64> {
    let um = |v: f64| (v * 1e3).round() as i64;
    let mut k = vec![p.cut.layer as i64, um(p.cut.line.1), um(p.cut.reach)];
    for l in std::iter::once(&p.cut.still).chain(p.loud.iter().map(|l| &l.1)) { for r in l { k.push(i64::MIN); k.extend(r.iter().flat_map(|i| [um(i.0), um(i.1)])) } }
    k
}
fn pieces(v: &View, st: &Stack, net: usize, loud: &[Loud]) -> Vec<Piece> {
    let b = v.b;
    let mut out = vec![];
    for t in b.raw_tracks.iter().filter(|t| t.net == net) {
        let l = f(isqrt(dist2(t.a, t.b)).unwrap_or(0));
        if l < 1e-3 { continue }
        let d = (f(t.b.x - t.a.x) / l, f(t.b.y - t.a.y) / l);
        let n = (l / EVERY).ceil().max(1.0) as usize;
        for k in 0..n {
            if b.clock.spent() { return out }
            let u = l * (k as f64 + 0.5) / n as f64;
            let c = (f(t.a.x) + d.0 * u, f(t.a.y) + d.1 * u);
            let at = Pt { x: (c.0 * 1e6) as Z, y: (c.1 * 1e6) as Z };
            if v.pads[net].iter().any(|i| { let p = &b.model.board.pads[b.pads[*i].pad]; p.l0 <= t.layer && t.layer <= p.l1 && p.r.has(at) }) { continue }
            let on = |p: Pt| { let q = (f(p.x) - c.0, f(p.y) - c.1); (q.0 * d.1 - q.1 * d.0, q.0 * d.0 + q.1 * d.1) };
            let all = across(v, at, &on, net);
            let own = st.copper[t.layer];
            let near = (0..all.len()).filter(|l| *l != t.layer && all[*l].iter().any(|(_, i)| i.0 <= 0.0 && i.1 >= 0.0)).map(|l| (st.copper[l].0 - own.1).max(own.0 - st.copper[l].1)).fold(REACH / 4.0, f64::min);
            let line = (-f(t.w) / 2.0, f(t.w) / 2.0);
            // other copper stands still, whatever it is of: something drives it
            let of = |ok: &dyn Fn(usize) -> bool| tidy(st, Cut { layer: t.layer, line, mate: None, still: all.iter().map(|l| { let mut r: Vec<(f64, f64)> = l.iter().filter(|(n, _)| ok(*n)).map(|x| x.1).collect(); r.sort_by(|a, b| a.0.total_cmp(&b.0)); r }).collect(), reach: (4.0 * near).max(1.0) }, near);
            let loud: Vec<_> = loud.iter().filter_map(|x| { let s = of(&|n| n == x.net).still; s.iter().any(|l| !l.is_empty()).then_some((x.net, s)) }).collect();
            out.push(Piece { len: l / n as f64, at, cut: of(&|_| true), loud });
        }
    }
    out
}
fn solve(st: &Stack, all: &[Piece], known: &mut Known, clock: &super::extract::Clock) -> bool {
    let mut new: BTreeMap<Vec<i64>, &Piece> = all.iter().map(|p| (key(p), p)).filter(|(k, _)| !known.contains_key(k)).collect();
    let full = known.len() + new.len() > MOST;
    while known.len() + new.len() > MOST { new.pop_last(); }
    let new: Vec<_> = new.into_iter().collect();
    let hands = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || { let mut done = vec![]; while let Some((k, p)) = new.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) { if clock.spent() { break } let l: Vec<_> = p.loud.iter().map(|l| l.1.clone()).collect(); done.push((k.clone(), capacitance(st, &p.cut, &l))) } done };
    let done: Vec<_> = std::thread::scope(|t| { let all: Vec<_> = (0..hands).map(|_| t.spawn(work)).collect(); all.into_iter().filter_map(|h| h.join().ok()).flatten().collect() });
    known.extend(done);
    full
}
fn mv(v: f64) -> String { if v < 0.9995 { format!("{:.0} mV", v * 1e3) } else { format!("{v:.1} V") } }

pub(super) fn check(v: &mut View, s: &Settings, out: &mut Report, errs: &mut Vec<String>) {
    let b = v.b;
    let of = by_part(v);
    let mut told: BTreeMap<usize, Option<f64>> = BTreeMap::new();
    for (n, u) in &s.noisy { match v.net(n) { Some(net) => { told.insert(net, u.map(f)); } None => errs.push(format!("noisy {n}: no such net")) } }
    let mut meek: Vec<usize> = vec![];
    for n in &s.quiet { match v.net(n) { Some(net) => meek.push(net), None => errs.push(format!("quiet {n}: no such net")) } }
    let volts: HashMap<usize, f64> = s.volts.iter().filter_map(|(n, u)| Some((v.net(n)?, f(*u)))).collect();
    let level = |n: usize| volts.get(&n).copied().or_else(|| named_volts(&b.nets[n]));
    let mut loud: Vec<Loud> = vec![];
    let mut quiet: Vec<(usize, Quiet)> = vec![];
    for net in 1..b.nets.len() {
        let name = &b.nets[net];
        if v.pads[net].len() < 2 || !s.on("crosstalk", &[name]) { continue }
        let chips = || v.pads[net].iter().filter(|i| v.chip(**i)).map(|i| &b.pads[*i]);
        if meek.contains(&net) { quiet.push((net, Quiet::Told)); continue }
        if let Some(u) = told.get(&net) { let known = u.or_else(|| level(net)); loud.push(Loud { net, volts: known.unwrap_or(LOGIC), guess: known.is_none(), what: "noisy" }); continue }
        if v.ground[net] { continue }
        if switching(v, net, &of) {
            // it swings by what the converter takes in, or, stepping up, puts out
            let feeds: Vec<usize> = v.pads[net].iter().filter(|i| v.chip(**i) || letters(v.part(**i)) == "L").flat_map(|i| &of[&b.pads[*i].part]).map(|k| v.net_of(*k)).filter(|n| *n != net && v.supply[*n]).collect();
            let most = feeds.iter().filter_map(|n| level(*n)).fold(None, |m: Option<f64>, u| Some(m.map_or(u, |m| m.max(u))));
            let set = volts.get(&net).copied();
            loud.push(Loud { net, volts: set.or(most).unwrap_or(SWITCH), guess: set.is_none() && (most.is_none() || feeds.iter().any(|n| level(*n).is_none())), what: "a switching node" });
            continue
        }
        if v.supply[net] { continue }
        if v.pads[net].iter().any(|i| is_crystal(v, *i)) { if chips().next().is_some() { quiet.push((net, Quiet::Crystal)) } continue }
        if ticks(v, net) { loud.push(Loud { net, volts: volts.get(&net).copied().unwrap_or(LOGIC), guess: false, what: "a clock" }); continue }
        let kind = chips().find_map(|p| sensitive(&p.what)).or_else(|| if unnamed(name) { None } else { is_analog(leaf(name)).then_some(Quiet::Analog) });
        // an analog net an output drives is held by it
        match kind { Some(q) if !held(v, net, &of) && !(q == Quiet::Analog && chips().any(|p| p.kind.starts_with("output"))) => quiet.push((net, q)), _ => {} }
    }
    if loud.is_empty() || quiet.is_empty() { return }
    if !b.stacked && b.layers.len() > 2 { v.skipped.push("crosstalk: the board file has no stackup (File, Board Setup, Physical Stackup)".into()); return }
    let st = stack(b);
    let mut known = Known::new();
    let (mut full, mut results): (bool, Vec<(f64, String)>) = (false, vec![]);
    for (net, kind) in quiet {
        let name = &b.nets[net];
        let run = pieces(v, &st, net, &loud);
        out.checked.quiet += 1;
        if run.iter().all(|p| p.loud.is_empty()) { continue }
        full |= solve(&st, &run, &mut known, &b.clock);
        if b.clock.spent() { return }
        let loads = if kind == Quiet::Crystal && v.pads[net].iter().any(|i| letters(v.part(*i)) == "C") { LOAD } else { 0.0 };
        let mut total = PIN + loads;
        // each noisy net: the capacitance to it, the length beside it, and the piece with the most
        let mut to: BTreeMap<usize, Vec<(f64, &Piece, usize)>> = BTreeMap::new();
        for p in &run {
            let Some(Some((c, m))) = known.get(&key(p)) else { continue };
            total += c * p.len;
            for (k, m) in m.iter().enumerate() { to.entry(p.loud[k].0).or_default().push((*m, p, k)) }
        }
        let mut hits: Vec<(f64, &Loud, Vec<(f64, &Piece, usize)>)> = to.into_iter().filter_map(|(n, l)| { let x = loud.iter().find(|x| x.net == n)?; Some((x.volts * l.iter().map(|(m, p, _)| m * p.len).sum::<f64>() / total, x, l)) }).collect();
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        let Some((most, x, l)) = hits.first() else { continue };
        out.figures.push(Figure { unit: Unit::Moved, name: format!("{} by {}", leaf(name), leaf(&b.nets[x.net])), value: *most, want: None, spread: None });
        if *most >= 0.001 { results.push((*most, format!("{}: {} from {}", leaf(name), mv(*most), leaf(&b.nets[x.net])))) }
        if *most <= f(s.noise) / 1e3 { continue }
        let (peak, p, k) = l.iter().max_by(|a, b| a.0.total_cmp(&b.0)).copied().unwrap();
        let beside: f64 = l.iter().filter(|i| i.0 > 0.2 * peak).map(|i| i.1.len).sum();
        let own = p.loud[k].1[p.cut.layer].iter().map(|i| (i.0 - p.cut.line.1).max(p.cut.line.0 - i.1)).fold(f64::MAX, f64::min);
        let other = (0..b.layers.len()).filter(|l| *l != p.cut.layer && !p.loud[k].1[*l].is_empty()).min_by_key(|l| l.abs_diff(p.cut.layer));
        let how = match other { Some(l) if own > 0.5 => format!("on {} with the other on {}", b.layers[p.cut.layer], b.layers[l]), _ => format!("{own:.2} mm apart on {}", b.layers[p.cut.layer]) };
        let more: Vec<String> = hits[1..].iter().filter(|h| h.0 >= 0.01).map(|h| format!("{} {}", mv(h.0), leaf(&b.nets[h.1.net]))).collect();
        let (is, cure) = match kind {
            Quiet::Feedback => ("a pin its regulator listens to", "Keep it short and away from the coil: its resistors next to the pin, ground copper between the two"),
            Quiet::Crystal => ("a crystal's side", "Put the crystal next to its pins, with ground copper round it, and take the other track elsewhere"),
            Quiet::Analog => ("an analog input", "Take it away from the other track, with ground copper between, or give it a small capacitor to ground at the input"),
            Quiet::Told => ("marked quiet", "Take it away from the other track, with ground copper between the two"),
        };
        let noisy = &b.nets[x.net];
        out.findings.push(warn("crosstalk", format!("{}: disturbed by {}", leaf(name), leaf(noisy)),
            format!("{noisy} ({}, {}{:.3} V) moves {name} ({is}) by about {} at each edge; the limit is {}. They are close for {beside:.1} mm, most so near {}: {how}.{}", x.what, if x.guess { "taken to swing at least " } else { "swinging " }, x.volts, mv(*most), mv(f(s.noise) / 1e3), place(p.at), if more.is_empty() { String::new() } else { format!(" Also: {}.", some(&more, 4)) }).replace(".000 V", " V"),
            vec![Anchor { net: name.clone(), layer: b.layers[p.cut.layer].clone(), ..anchor(format!("crosstalk {name} from {noisy}"), p.at) }],
            format!("{cure}. {}If it is meant to be so, `auto off crosstalk {}` in the board's .kicad_formal file ends the warning", if x.guess { format!("Say the true swing with `noisy {} VOLTS`. ", v.said(x.net)) } else { String::new() }, v.said(net))));
    }
    if full { v.skipped.push("crosstalk: not every place, the tracks' surroundings differ too much".into()) }
    results.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    if let Some(top) = results.first().map(|r| r.1.clone()) { out.findings.push(note("noise_levels", "info", &top, format!("At each edge of the other: {}. Nets not known to be noisy or sensitive can be named with `noisy NET VOLTS` and `quiet NET` in the board's .kicad_formal file.", some(&results.into_iter().map(|r| r.1).collect::<Vec<_>>(), 10)), "")) }
}
