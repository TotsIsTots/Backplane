//! What makes a board radiate, as far as its layout shows it. The way back of fast signals over a gap in the plane, and at a change of
//! plane, is `derive.rs`'s; here:
//!
//!  - `edge`: a fast track running along the edge of its plane, nearer than the plane is deep. The current that comes back under it is
//!    pressed against the edge and drives the whole board as an antenna: a paper at IEEE EMC 2000 ("FDTD and FEM/MOM modeling of EMI
//!    resulting from a trace near a PCB edge") measured 17.6 dB more at 0.6 of that depth from the edge than in the middle of the board, 13 dB at 1.7;
//!  - `loop`: a converter's current jumps between its input capacitor and its switches (an output capacitor when it steps up) at every
//!    edge; the loop it runs in should be small, and over ground. Texas Instruments' SNVA638A measured both: a capacitor 6 mm away
//!    instead of 2 took the switch node's spike from 2.5 to 6.1 V, no ground under the loop cost 6 dB. The length of the switch node
//!    itself made less than 1 dB there, so nothing is said of that.
use super::crosstalk::{by_part, switching, words};
use super::derive::{anchor, f, is_near, len, letters, over, place, warn, Report, Route, Settings, View};
use super::extract::Pcb;
use super::geom::{dist2, pt, Pt, Rect};
use super::interval::isqrt;
use super::pcb::Track;
use super::polygon::inside_eo;
use super::super::findings::Anchor;
use super::Z;
use std::collections::{BTreeMap, HashMap};

/// How far apart along a track the edge is looked for, and how fine the plane is felt for towards it.
const EVERY: Z = 250_000;
const FEEL: Z = 50_000;
/// How far a plane may stop short of the board's edge and still be the plane that ends there.
const BACK: Z = 1_000_000;
/// A cut-out no larger than this either way is a hole: the current goes round it.
const HOLE: Z = 10_000_000;

/// The point of a segment nearest to `p`.
fn onto(a: Pt, b: Pt, p: Pt) -> Pt {
    let (dx, dy, l2) = (b.x - a.x, b.y - a.y, dist2(a, b).max(1));
    let k = ((p.x - a.x) * dx + (p.y - a.y) * dy).clamp(0, l2);
    pt(a.x + dx * k / l2, a.y + dy * k / l2)
}
/// The board's edge and its large cut-outs, without the holes.
pub(super) fn rim(b: &Pcb) -> Vec<(Pt, Pt)> {
    // pieces that meet are one shape; ends are a hundredth of a millimetre apart at the most
    let key = |p: Pt| ((p.x + 5_000).div_euclid(10_000), (p.y + 5_000).div_euclid(10_000));
    let mut up: Vec<usize> = (0..b.edges.len()).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize { while up[i] != i { up[i] = up[up[i]]; i = up[i] } i }
    let mut ends: HashMap<(Z, Z), usize> = HashMap::new();
    for (i, (p, q)) in b.edges.iter().enumerate() { for e in [*p, *q] { let j = *ends.entry(key(e)).or_insert(i); let (x, y) = (root(&mut up, i), root(&mut up, j)); up[x] = y } }
    let mut boxes: HashMap<usize, Rect> = HashMap::new();
    for (i, (p, q)) in b.edges.iter().enumerate() {
        let r = boxes.entry(root(&mut up, i)).or_insert(Rect::new(p.x, p.y, p.x, p.y));
        for e in [p, q] { *r = Rect::new(r.x0.min(e.x), r.y0.min(e.y), r.x1.max(e.x), r.y1.max(e.y)) }
    }
    let size = |r: &Rect| (r.x1 - r.x0).max(r.y1 - r.y0);
    // (a board smaller than a hole is still a board)
    let most = boxes.values().map(size).max().unwrap_or(0);
    b.edges.iter().enumerate().filter(|(i, _)| { let z = size(&boxes[&root(&mut up, *i)]); z > HOLE || z == most }).map(|(_, e)| *e).collect()
}
fn far(a: Pt, b: Pt) -> Z { isqrt(dist2(a, b)).unwrap_or(0) }

/// How much copper of its plane lies beyond a track towards the board's edge, and how deep the plane is, where that is less than the
/// plane is deep. None in the clear, with no plane there (`return` says so), or with ground copper between track and edge that a via ties down.
fn hugs(v: &View, rim: &[(Pt, Pt)], t: &Track, p: Pt, tie: Z) -> Option<(Z, Z)> {
    let b = v.b;
    // the nearest plane over or under the track
    let on = |l: usize, q: Pt| v.planes[l].iter().any(|(r, f)| r.has(q) && inside_eo(&f.poly, q));
    let deep = |l: usize| if l > t.layer { b.depth[l] - b.copper[l] - b.depth[t.layer] } else { b.depth[t.layer] - b.copper[t.layer] - b.depth[l] };
    let (h, l) = [t.layer.checked_sub(1), Some(t.layer + 1)].into_iter().flatten().filter(|l| *l < b.layers.len() && on(*l, p)).map(|l| (deep(l).max(1), l)).min()?;
    let most = t.w / 2 + h + BACK;
    let (d2, q) = rim.iter().filter(|(a, c)| a.x.min(c.x) - most <= p.x && p.x <= a.x.max(c.x) + most && a.y.min(c.y) - most <= p.y && p.y <= a.y.max(c.y) + most)
        .map(|(a, c)| { let q = onto(*a, *c, p); (dist2(p, q), q) }).min()?;
    if d2 > most * most || d2 == 0 { return None }
    let d = far(p, q);
    let (mut last, mut guard) = (0, false);
    for k in 0..=d / FEEL {
        let s = k * FEEL;
        let x = pt(p.x + (q.x - p.x) * s / d, p.y + (q.y - p.y) * s / d);
        // (a hole for a via is no end: the plane's last copper counts)
        if on(l, x) { last = s }
        guard |= s > t.w / 2 && !guard && v.planes[t.layer].iter().any(|(r, f)| v.ground[f.net] && r.has(x) && inside_eo(&f.poly, x)) && b.model.board.vias.iter().any(|g| v.ground[g.net] && dist2(g.c, x) <= tie * tie);
    }
    let left = (last - t.w / 2).max(0);
    (left < h && !guard).then_some((left, h))
}

/// `edge` for one signal.
pub(super) fn edge(v: &View, s: &Settings, rim: &[(Pt, Pt)], x: &Route, out: &mut Report) {
    let b = v.b;
    // the most of one net, and its nearest place
    let mut worst: Option<(Z, usize, (Z, Z, Pt, usize))> = None;
    for net in &x.nets {
        let (mut sum, mut near): (Z, Option<(Z, Z, Pt, usize)>) = (0, None);
        for t in b.raw_tracks.iter().filter(|t| t.net == *net) {
            let l = far(t.a, t.b);
            let n = (l / EVERY).max(1);
            for k in 0..n {
                if b.clock.spent() { return }
                let p = pt(t.a.x + (t.b.x - t.a.x) * (2 * k + 1) / (2 * n), t.a.y + (t.b.y - t.a.y) * (2 * k + 1) / (2 * n));
                let Some((left, h)) = hugs(v, rim, t, p, s.stitch) else { continue };
                sum += l / n;
                if near.is_none_or(|w| left < w.0) { near = Some((left, h, p, t.layer)) }
            }
        }
        if let Some(near) = near { if worst.as_ref().is_none_or(|w| sum > w.0) { worst = Some((sum, *net, near)) } }
    }
    let Some((sum, net, (left, h, p, layer))) = worst.filter(|w| over(w.0, s.edge)) else { return };
    let name = &b.nets[net];
    out.findings.push(warn("edge", format!("{}: runs along the board's edge", x.name),
        format!("{name} runs {} nearer to the edge of its plane than the plane is deep ({:.2} mm); most so on {} near {}, with {:.2} mm of plane beyond it. Its return current is pressed against the edge there, and the board radiates far more than with the track farther in.", len(sum), f(h), b.layers[layer], place(p), f(left)),
        vec![Anchor { net: name.clone(), layer: b.layers[layer].clone(), ..anchor(format!("{} {} edge", x.who(), b.nets[x.nets[0]]), p) }],
        format!("Move the {} in, by {:.1} mm or more, or run ground copper between it and the edge with a via to the plane every {:.0} mm. If the signal is slow enough not to matter, `auto off edge {}` in the board's .kicad_formal file ends the warning", x.who(), f(h - left).max(0.1), f(2 * s.stitch), v.said(x.nets[0]))));
}

/// The straight way between two pads' copper, through the board too when they are on different sides.
fn gap(v: &View, a: usize, b: usize) -> Z {
    let pad = |i: usize| &v.b.model.board.pads[v.b.pads[i].pad];
    let (p, q) = (pad(a), pad(b));
    let (dx, dy) = ((p.r.x0 - q.r.x1).max(q.r.x0 - p.r.x1).max(0), (p.r.y0 - q.r.y1).max(q.r.y0 - p.r.y1).max(0));
    let down = if p.l1 < q.l0 { v.b.depth[q.l0] - v.b.depth[p.l1] } else if q.l1 < p.l0 { v.b.depth[p.l0] - v.b.depth[q.l1] } else { 0 };
    isqrt(dx * dx + dy * dy).unwrap_or(0) + down
}
/// Pins of a converter that carry its input current, and its output's when it steps up: the first of these names it has.
const IN: [&str; 14] = ["PVIN", "VINP", "PVDD", "VIN", "PVCC", "IN", "VDD", "VCC", "VBUS", "VBAT", "VS", "VCCIN", "VSUP", "VM"];
const OUT: [&str; 4] = ["PVOUT", "VOUT", "VO", "OUT"];
/// A capacitor too slow for the edges: electrolytic and tantalum ones, by their footprints.
fn slow(lib: &str) -> bool { let l = lib.rsplit(':').next().unwrap_or(lib); l.starts_with("CP_") || ["elec", "tantal", "polar"].iter().any(|k| l.to_ascii_lowercase().contains(k)) }

/// A converter's loop: its pads two by two, each way over copper from one part to the next.
struct Loop { ways: Vec<(usize, usize)>, len: Z, cap: usize }
impl Loop { fn parts(&self, v: &View) -> Vec<String> { let mut r: Vec<String> = vec![]; for (a, b) in &self.ways { for i in [*a, *b] { let n = v.part(i).to_string(); if !r.contains(&n) { r.push(n) } } } r } }

/// `loop` for every converter that has its switches inside. Says how many were looked at.
pub(super) fn loops(v: &mut View, s: &Settings, out: &mut Report) {
    let b = v.b;
    let of = by_part(v);
    let mut by_chip: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for net in 1..b.nets.len() {
        if !switching(v, net, &of) { continue }
        for i in &v.pads[net] { if v.chip(*i) { let c = by_chip.entry(b.pads[*i].part).or_default(); if !c.contains(&net) { c.push(net) } } }
    }
    for (chip, nets) in by_chip {
        let name = &b.refs[chip];
        if !s.on("loop", &[name]) { continue }
        let mut found: Vec<Loop> = vec![];
        for net in &nets {
            match one(v, chip, *net, &nets, &of) { Ok(l) => found.extend(l), Err(why) => v.skipped.push(format!("{name}'s switching loop: {why}")) }
        }
        out.checked.loops += found.len();
        found.sort_by_key(|l| std::cmp::Reverse(l.len));
        let Some(l) = found.iter().find(|l| over(l.len, s.hot)).or_else(|| found.iter().find(|l| 2 * l.len > s.hot && bare(v, l).is_some())) else { continue };
        let open = bare(v, l);
        let ways: Vec<String> = l.ways.iter().map(|(p, q)| format!("{} to {} {}", b.pads[*p].name, b.pads[*q].name, len(gap(v, *p, *q)))).collect();
        let what = format!("At every edge {name}'s current jumps round the loop of {}: {}.", l.parts(v).join(", "), ways.join(", "));
        let at = Anchor { reference: name.clone(), ..anchor(format!("{name} switching loop"), b.pads[l.ways[0].0].centre) };
        let off = format!("If this is intended, `auto off loop {name}` in the board's .kicad_formal file ends the warning");
        let ground = |p: Pt| format!("no ground copper under part of it, near {}", place(p));
        if over(l.len, s.hot) {
            out.findings.push(warn("switching_loop", format!("{name}: switching loop {} long between its parts", len(l.len)),
                format!("{what} The limit is {} in all, pad to pad. The longer the loop, the more it radiates and the higher the switch node's spikes.{}", len(s.hot), open.map_or(String::new(), |p| format!(" There is also {} on the next layer.", ground(p)))),
                vec![at], format!("{}. {off}", cure(v, l, chip))));
        } else if let Some(p) = open {
            out.findings.push(warn("switching_loop", format!("{name}: no ground under its switching loop"),
                format!("{what} There is {}, on the layer next to its parts, for the current to be mirrored in: the loop radiates more."  , ground(p)),
                vec![Anchor { x: f(p.x), y: f(p.y), ..at }], format!("Keep the ground on the next layer whole under {}. {off}", l.parts(v).join(", "))));
        }
    }
}
/// What to put where, by the loop's pads.
fn cure(v: &View, l: &Loop, chip: usize) -> String {
    let (cap, pads) = (v.part(l.cap), &v.b.pads);
    let mut ends: Vec<usize> = l.ways.iter().flat_map(|w| [w.0, w.1]).filter(|i| pads[*i].part != pads[l.cap].part).collect();
    let diode = ends.iter().copied().find(|i| pads[*i].part != chip);
    let Some(d) = diode else { return format!("Put a ceramic capacitor right at {} and {}, or move {cap} there", pads[ends[0]].name, pads[ends[1]].name) };
    // the chip and the diode meet at the switch node; the capacitor closes the loop at their other pads
    let meet = l.ways.iter().find(|w| pads[w.0].part != pads[l.cap].part && pads[w.1].part != pads[l.cap].part).copied().unwrap_or(l.ways[0]);
    ends.retain(|i| *i != meet.0 && *i != meet.1);
    let pin = if pads[meet.0].part == chip { meet.0 } else { meet.1 };
    format!("Put {} right at {}, and a ceramic capacitor ({cap} or another) right between {}", v.part(d), pads[pin].name, ends.iter().map(|i| pads[*i].name.as_str()).collect::<Vec<_>>().join(" and "))
}
/// The loop of a chip's switch net: `Err` says why it cannot be told; none with no ceramic capacitor there (`decap` says so).
fn one(v: &View, chip: usize, net: usize, all: &[usize], of: &HashMap<usize, Vec<usize>>) -> Result<Option<Loop>, &'static str> {
    let b = v.b;
    let near = |r: &str| v.pads[net].iter().copied().filter(|i| letters(v.part(*i)) == r).collect::<Vec<_>>();
    if !near("Q").is_empty() { return Err("its transistors are parts of their own") }
    let others = |i: usize| of[&b.pads[i].part].iter().copied().filter(|k| v.net_of(*k) != net && v.net_of(*k) != 0).collect::<Vec<_>>();
    let coil: Vec<usize> = near("L").into_iter().flat_map(others).map(|k| v.net_of(k)).collect();
    let sw: Vec<usize> = v.pads[net].iter().copied().filter(|i| b.pads[*i].part == chip).collect();
    let pins = |names: &[&str], ok: &dyn Fn(usize) -> bool| -> Vec<usize> {
        names.iter().map(|n| of[&chip].iter().copied().filter(|i| { let k = v.net_of(*i); k != 0 && k != net && !v.ground[k] && ok(k) && words(&b.pads[*i].what).first().is_some_and(|w| w == n) }).collect::<Vec<_>>()).find(|p| !p.is_empty()).unwrap_or_default()
    };
    let gnd: Vec<usize> = { let g: Vec<usize> = of[&chip].iter().copied().filter(|i| v.ground[v.net_of(*i)]).collect(); let p: Vec<usize> = g.iter().copied().filter(|i| b.pads[*i].what.to_ascii_uppercase().starts_with('P')).collect(); if p.is_empty() { g } else { p } };
    // ceramic capacitors from a net to ground: the pad on each
    let caps = |n: usize| -> Vec<(usize, usize)> { v.pads[n].iter().copied().filter(|i| letters(v.part(*i)) == "C" && !slow(&b.libs[b.pads[*i].part])).flat_map(|i| over_part(v, i, of).into_iter().filter(|k| v.ground[v.net_of(*k)]).map(move |k| (i, k))).collect() };
    let short = |a: &[usize], z: usize| a.iter().copied().map(|i| (gap(v, i, z), i)).min();
    let mut best: Option<Loop> = None;
    let mut take = |ways: Vec<(usize, usize)>, cap: usize| { let len = ways.iter().map(|w| gap(v, w.0, w.1)).sum(); if best.as_ref().is_none_or(|b| len < b.len) { best = Some(Loop { ways, len, cap }) } };
    // a diode carries the current the chip's switch leaves off: to ground, stepping down; to the output, stepping up
    let diodes: Vec<(usize, usize)> = near("D").into_iter().flat_map(|d| others(d).into_iter().map(move |k| (d, k))).collect();
    if let Some((_, k)) = diodes.iter().find(|(_, k)| !v.ground[v.net_of(*k)]) {
        let to = v.net_of(*k);
        for (c, g) in caps(to) { for (d, k) in diodes.iter().filter(|x| v.net_of(x.1) == to) { if let (Some(a), Some(z)) = (short(&sw, *d), short(&gnd, g)) { take(vec![(a.1, *d), (*k, c), (g, z.1)], c) } } }
        return Ok(best)
    }
    let two = coil.iter().any(|n| all.contains(n));
    let outs = pins(&OUT, &|k| !coil.contains(&k));
    let ins = pins(&IN, &|k| two || !coil.contains(&k));
    // a chip that steps up has its output on a pin away from the coil; one that does both has a loop at either end
    let hot = if if two { all.first() == Some(&net) } else { outs.is_empty() } { ins } else { outs };
    if hot.is_empty() { return Err("its supply pin is not known by its name") }
    if gnd.is_empty() && diodes.is_empty() { return Err("it has no ground pin") }
    for h in &hot { for (c, g) in caps(v.net_of(*h)) {
        if diodes.is_empty() { if let Some(z) = short(&gnd, g) { take(vec![(*h, c), (g, z.1)], c) } }
        else { for (d, k) in &diodes { if let Some(a) = short(&sw, *d) { take(vec![(*h, c), (g, *k), (*d, a.1)], c) } } }
    } }
    Ok(best)
}
fn over_part(v: &View, i: usize, of: &HashMap<usize, Vec<usize>>) -> Vec<usize> { of[&v.b.pads[i].part].iter().copied().filter(|k| v.net_of(*k) != v.net_of(i)).collect() }

/// Where more than a quarter of the loop has no ground on the layer next to its parts. (Between pads on both sides of the board nothing is said.)
fn bare(v: &View, l: &Loop) -> Option<Pt> {
    let b = v.b;
    let pad = |i: usize| &b.model.board.pads[b.pads[i].pad];
    let mid = |r: &Rect| pt((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2);
    let layer = pad(l.ways[0].0).l0;
    if !l.ways.iter().all(|w| [w.0, w.1].iter().all(|i| pad(*i).l0 == layer && (pad(*i).l1 == layer))) { return None }
    let next = if layer == 0 { 1 } else { layer - 1 };
    if next >= b.layers.len() { return None } // (a board of one layer has none under it)
    let mut miss: Vec<Pt> = vec![];
    let mut all = 0;
    for (a, z) in &l.ways {
        let (p, q) = (mid(&pad(*a).r), mid(&pad(*z).r));
        let n = (far(p, q) / 200_000).max(1);
        for k in 0..=n {
            let x = pt(p.x + (q.x - p.x) * k / n, p.y + (q.y - p.y) * k / n);
            all += 1;
            if !v.planes[next].iter().any(|(r, f)| v.ground[f.net] && r.has(x) && inside_eo(&f.poly, x)) && !is_near(v, x, next) { miss.push(x) }
        }
    }
    (4 * miss.len() > all).then(|| miss[miss.len() / 2])
}
