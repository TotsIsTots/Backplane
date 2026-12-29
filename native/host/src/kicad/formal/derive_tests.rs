//! The board checks on small boards written here, each with one thing wrong (or nothing).
use super::derive::{self, both, check, check_for, is_ground, over, Report, Settings};
use super::extract;
use super::spread::Left;
use super::supply::Copper;

pub(super) fn board(layers: &str, body: &str) -> extract::Pcb {
    let text = format!("(kicad_pcb (version 20241229) (generator \"pcbnew\") (general (thickness 1.6)) (layers {layers}) (net 0 \"\")\n{body}\n)");
    extract::pcb(text.as_bytes()).expect("a board")
}
pub(super) const TWO: &str = r#"(0 "F.Cu" signal) (2 "B.Cu" signal)"#;
pub(super) const SIX: &str = r#"(0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (8 "In3.Cu" signal) (10 "In4.Cu" signal) (2 "B.Cu" signal)"#;
pub(super) const FOUR: &str = r#"(0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)"#;

/// A part at a place: its pads as (number, x, y, net, pin type), on the front.
pub(super) fn part(r: &str, x: f64, y: f64, pads: &[(&str, f64, f64, &str, &str)]) -> String {
    let ps: String = pads.iter().map(|(n, px, py, net, ty)| format!("(pad \"{n}\" smd rect (at {px} {py}) (size 0.4 0.4) (layers \"F.Cu\" \"F.Mask\") (net \"{net}\") (pintype \"{ty}\"))")).collect();
    format!("(footprint \"x\" (layer \"F.Cu\") (at {x} {y}) (property \"Reference\" \"{r}\" (at 0 0)) {ps})\n")
}
pub(super) fn track(net: &str, layer: &str, w: f64, ps: &[(f64, f64)]) -> String {
    ps.windows(2).map(|p| format!("(segment (start {} {}) (end {} {}) (width {w}) (layer \"{layer}\") (net \"{net}\"))\n", p[0].0, p[0].1, p[1].0, p[1].1)).collect()
}
fn via(net: &str, x: f64, y: f64) -> String { format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"{net}\"))\n") }
pub(super) fn zone(net: &str, layer: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("(zone (net \"{net}\") (layer \"{layer}\") (filled_polygon (layer \"{layer}\") (pts (xy {x0} {y0}) (xy {x1} {y0}) (xy {x1} {y1}) (xy {x0} {y1}))))\n")
}
/// The checks of a pair but its impedance, which has its own tests.
fn shape(b: &extract::Pcb, text: &str) -> Report { check(b, &format!("auto off impedance\n{text}")) }
pub(super) fn rules(r: &Report) -> Vec<&str> { r.findings.iter().map(|f| f.rule.as_str()).collect() }

/// U1's supply pin at (10, 10), a capacitor `gap` mm along a track to its right.
fn supplied(gap: f64) -> String {
    part("U1", 10.0, 10.0, &[("1", 0.0, 0.0, "/+3V3", "power_in"), ("2", 0.0, 2.0, "GND", "power_in")])
        + &part("C1", 10.0 + gap, 10.0, &[("1", 0.0, 0.0, "/+3V3", "passive"), ("2", 0.0, 1.0, "GND", "passive")])
        + &track("/+3V3", "F.Cu", 0.2, &[(10.0, 10.0), (10.0 + gap, 10.0)])
}

#[test] fn a_capacitor_is_measured_along_the_copper() {
    let near = check(&board(TWO, &supplied(3.0)), "auto off supply");
    assert!(near.findings.is_empty(), "{:?}", near.findings); assert_eq!(near.checked.pins, 1);
    let far = check(&board(TWO, &supplied(12.0)), "auto off supply");
    assert_eq!(rules(&far), ["decoupling"]);
    let f = &far.findings[0];
    assert!(f.severity == "warning" && f.detail.contains("U1.1 on /+3V3 is C1, 12.0 mm away"), "{f:?}");
    let a = &f.anchors[0];
    assert_eq!((a.pin.as_str(), a.at, a.x, a.y), ("U1.1", true, 10.0, 10.0));
    // two millimetres apart in the air, twelve along the track
    let body = part("U1", 10.0, 10.0, &[("1", 0.0, 0.0, "VCC", "power_in"), ("2", 0.0, -2.0, "GND", "power_in")]) + &part("C1", 12.0, 10.0, &[("1", 0.0, 0.0, "VCC", "passive"), ("2", 1.0, 0.0, "GND", "passive")])
        + &track("VCC", "F.Cu", 0.2, &[(10.0, 10.0), (10.0, 16.0), (12.0, 16.0), (12.0, 10.0)]);
    assert!(check(&board(TWO, &body), "").findings[0].detail.contains("14.0 mm away"));
}

#[test] fn a_findings_id_outlives_a_move_of_the_part() {
    use super::super::findings::base_id;
    let id = |gap| base_id(&check(&board(TWO, &supplied(gap)), "").findings[0]);
    assert_eq!(id(12.0), id(13.5));
}

#[test] fn a_supply_with_no_capacitor_and_one_not_routed_yet() {
    let u = part("U1", 10.0, 10.0, &[("1", 0.0, 0.0, "VDD", "power_in"), ("2", 0.0, 2.0, "GND", "power_in")]);
    let feed = part("J1", 1.0, 1.0, &[("1", 0.0, 0.0, "VDD", "power_in"), ("2", 0.0, 2.0, "GND", "power_in")]);
    let r = check(&board(TWO, &(u.clone() + &feed)), "");
    // the connector's own supply pin asks for none; it is what feeds U1
    assert_eq!(rules(&r), ["decoupling", "supply_currents"]); assert!(r.findings[0].title.starts_with("U1: no decoupling capacitor on VDD"));
    // a capacitor between two supplies is not one to ground
    let between = part("C1", 11.0, 10.0, &[("1", 0.0, 0.0, "VDD", "passive"), ("2", 1.0, 0.0, "VCC", "passive")]);
    assert_eq!(rules(&check(&board(TWO, &(u.clone() + &feed + &between)), "auto off supply")), ["decoupling"]);
    // the capacitor is there, its track is not: said once, as not checked
    let c = part("C1", 11.0, 10.0, &[("1", 0.0, 0.0, "VDD", "passive"), ("2", 1.0, 0.0, "GND", "passive")]);
    let r = check(&board(TWO, &(u + &feed + &c)), "auto off supply");
    assert_eq!(rules(&r), ["not_checked"]); assert_eq!(r.findings[0].severity, "info");
}

/// Tracks whose copper touches are joined though their middle lines do not meet; a corner is no second way.
#[test] fn wide_tracks_that_overlap_are_one_copper() {
    let ends = |x1: f64, y1: f64| pad_at("J1", 0.0, 0.0) + &pad_at("U1", x1, y1);
    let b = |body: String| board(TWO, &body);
    let lost = |b: &extract::Pcb| Copper::with(b, 1, 6000.0, Left::default()).solve(&[0], &[(1, 1.0)]).map(|s| s.lost[&1]);
    let whole = lost(&b(ends(20.0, 0.0) + &track("VCC", "F.Cu", 4.0, &[(0.0, 0.0), (20.0, 0.0)]))).unwrap();
    // half a millimetre short of the next, 4 mm wide: the round ends overlap
    let short = b(ends(20.0, 0.0) + &track("VCC", "F.Cu", 4.0, &[(0.0, 0.0), (10.0, 0.0)]) + &track("VCC", "F.Cu", 4.0, &[(10.5, 0.0), (20.0, 0.0)]));
    assert_eq!(extract::overlaps(&short, 1).len(), 1);
    assert!((lost(&short).unwrap() / whole - 1.0).abs() < 0.01, "{:?} {whole}", lost(&short));
    let g = extract::net_graph(&short, 1); let far = super::graph::sssp(g.n, &g.edges.iter().map(|e| (e.0, e.1, e.3)).collect::<Vec<_>>(), g.pad_node[&0], 1 << 60).unwrap()[g.pad_node[&1]];
    assert_eq!(far, 20_000_000);
    // a narrow track that ends well inside a wide one touches it with all its width; a thin one that touches both does not carry the rest
    let o = extract::overlaps(&b(track("VCC", "F.Cu", 4.0, &[(0.0, 0.0), (20.0, 0.0)]) + &track("VCC", "F.Cu", 1.0, &[(10.0, 0.5), (10.0, 9.0)])), 1);
    assert_eq!(o.iter().map(|o| (o.w, o.d)).collect::<Vec<_>>(), [(1_000_000, 500_000)]);
    let both = b(ends(20.0, 0.0) + &track("VCC", "F.Cu", 4.0, &[(0.0, 0.0), (10.0, 0.0)]) + &track("VCC", "F.Cu", 0.3, &[(10.2, 3.0), (10.2, 0.2)]) + &track("VCC", "F.Cu", 4.0, &[(10.5, 0.0), (20.0, 0.0)]));
    assert!((lost(&both).unwrap() / whole - 1.0).abs() < 0.01, "{:?} {whole}", lost(&both));
    // too far apart to touch
    let apart = b(ends(20.0, 0.0) + &track("VCC", "F.Cu", 0.4, &[(0.0, 0.0), (10.0, 0.0)]) + &track("VCC", "F.Cu", 0.4, &[(10.5, 0.0), (20.0, 0.0)]));
    assert!(extract::overlaps(&apart, 1).is_empty() && Copper::with(&apart, 1, 6000.0, Left::default()).reached(&[0]) == [0]);
    // one that ends beside another, two that cross, one that ends just off a pad
    for body in [track("VCC", "F.Cu", 1.0, &[(0.0, 0.0), (20.0, 0.0)]) + &track("VCC", "F.Cu", 1.0, &[(10.0, 0.4), (10.0, 9.0)]),
                 track("VCC", "F.Cu", 1.0, &[(0.0, 0.0), (20.0, 0.0)]) + &track("VCC", "F.Cu", 1.0, &[(10.0, -3.0), (10.0, 9.0)]),
                 track("VCC", "F.Cu", 1.0, &[(0.0, 0.0), (10.0, 0.0), (10.0, 8.5)])] {
        let b = b(ends(10.0, 9.0) + &body);
        assert_eq!(extract::overlaps(&b, 1).len(), 1, "{body}"); assert_eq!(Copper::with(&b, 1, 6000.0, Left::default()).reached(&[0]), [0, 1], "{body}");
    }
    // corners, a branch, a bend in short pieces: joined already
    let bent = b(ends(9.0, 9.0) + &track("VCC", "F.Cu", 2.0, &[(0.0, 0.0), (5.0, 0.0), (5.3, 0.1), (5.5, 0.3), (5.6, 0.6), (5.6, 9.0), (9.0, 9.0)]) + &track("VCC", "F.Cu", 1.0, &[(3.0, 0.0), (3.0, 4.0)]) + &track("VCC", "F.Cu", 1.0, &[(5.6, 5.0), (8.0, 7.0)]));
    assert_eq!(extract::overlaps(&bent, 1), []);
}

/// A track through a row of pads reaches each at its own distance, from either end, and carries its own current past them, not twice.
#[test] fn a_track_across_a_pad_is_cut_there() {
    let g = |ends: [(f64, f64); 2]| { let b = board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_in"), ("2", 6.0, 0.1, "VCC", "power_in"), ("3", 20.0, 0.0, "VCC", "power_in")]) + &track("VCC", "F.Cu", 0.254, &ends)));
        let g = extract::net_graph(&b, 1); let d = |x: usize, y: usize| super::graph::sssp(g.n, &g.edges.iter().map(|e| (e.0, e.1, e.3)).collect::<Vec<_>>(), g.pad_node[&x], 1 << 60).unwrap()[g.pad_node[&y]];
        let flow = super::power::pdn_analyse(&super::power::PdnSpec { id: 0, n: g.n, edges: g.edges.iter().map(|e| (e.0, e.1, e.2)).collect(), src: g.pad_node[&0], dst: g.pad_node[&2], req: 1 }).value;
        (d(0, 1), d(1, 2), d(0, 2), flow) };
    assert_eq!(g([(0.0, 0.0), (20.0, 0.0)]), (6_000_000, 14_000_000, 20_000_000, 900));
    assert_eq!(g([(20.0, 0.0), (0.0, 0.0)]), (6_000_000, 14_000_000, 20_000_000, 900));
}

/// A USB pair from J1 to U1, 30 mm along y = 10 on the front, with `under` below it.
pub(super) fn pair(under: &str, extra: f64) -> String {
    part("J1", 0.0, 10.0, &[("1", 0.0, 0.0, "USB_D+", "passive"), ("2", 0.0, 0.6, "USB_D-", "passive")]) + &part("U1", 30.0, 10.0, &[("1", 0.0, 0.0, "USB_D+", "bidirectional"), ("2", 0.0, 0.6, "USB_D-", "bidirectional")])
        + &track("USB_D+", "F.Cu", 0.2, &[(0.0, 10.0), (15.0, 10.0), (30.0, 10.0)]) + &if extra > 0.0 { track("USB_D-", "F.Cu", 0.2, &[(0.0, 10.6), (15.0, 10.6), (15.0, 10.6 + extra), (15.4, 10.6 + extra), (15.4, 10.6), (30.0, 10.6)]) } else { track("USB_D-", "F.Cu", 0.2, &[(0.0, 10.6), (30.0, 10.6)]) }
        + under
}
#[test] fn a_pair_needs_a_plane_that_runs_on() {
    let whole = zone("GND", "B.Cu", -5.0, 0.0, 35.0, 30.0);
    let r = shape(&board(TWO, &pair(&whole, 0.0)), "");
    assert!(r.findings.is_empty(), "{:?}", r.findings); assert_eq!(r.checked.pairs, 1);
    // a slot of 6 mm under the pair
    let gap = zone("GND", "B.Cu", -5.0, 0.0, 12.0, 30.0) + &zone("GND", "B.Cu", 18.0, 0.0, 35.0, 30.0);
    let r = shape(&board(TWO, &pair(&gap, 0.0)), "");
    assert_eq!(rules(&r), ["return_path"]);
    // the pair is reported whole, once: the longer side's stretch (one piece of D-, two of D+ on either side of x = 15)
    assert!(r.findings[0].detail.contains(" runs 6.0 mm") || r.findings[0].detail.contains(" runs 6.1 mm"), "{}", r.findings[0].detail);
    // a hair's gap between two supplies' planes is short, and still the end of the plane
    let split = zone("GND", "B.Cu", -5.0, 0.0, 9.0, 30.0) + &zone("+5V", "B.Cu", 9.3, 0.0, 35.0, 30.0);
    let r = shape(&board(TWO, &pair(&split, 0.0)), "");
    assert_eq!(rules(&r), ["return_path"]); assert!(r.findings[0].title.ends_with("crosses a split in its plane") && (r.findings[0].anchors[0].x - 9.3).abs() < 0.2);
    // the plane two layers down is not next to the track
    assert_eq!(rules(&shape(&board(FOUR, &pair(&zone("GND", "In2.Cu", -5.0, 0.0, 35.0, 30.0), 0.0)), "")), ["return_path"]);
}

#[test] fn a_pairs_sides_are_compared_between_its_two_ends() {
    let g = zone("GND", "B.Cu", -5.0, 0.0, 35.0, 30.0);
    let r = shape(&board(TWO, &pair(&g, 3.0)), "");
    assert_eq!(rules(&r), ["skew"]); assert!(r.findings[0].detail.contains("6.0 mm apart"), "{}", r.findings[0].detail);
    assert!(shape(&board(TWO, &pair(&g, 3.0)), "limit skew 7").findings.is_empty());
    assert!(shape(&board(TWO, &pair(&g, 3.0)), "auto off skew USB_D-").findings.is_empty());
    // a stub off one side is copper, not length
    assert!(shape(&board(TWO, &(pair(&g, 0.0) + &track("USB_D+", "F.Cu", 0.2, &[(15.0, 10.0), (15.0, 2.0)]))), "").findings.is_empty());
}

#[test] fn a_pair_that_changes_plane_wants_a_ground_via() {
    let body = |more: &str| part("J1", 0.0, 10.0, &[("1", 0.0, 0.0, "TX_P", "passive"), ("2", 0.0, 1.0, "TX_N", "passive")])
        + &track("TX_P", "F.Cu", 0.2, &[(0.0, 10.0), (10.0, 10.0)]) + &track("TX_P", "B.Cu", 0.2, &[(10.0, 10.0), (20.0, 10.0)]) + &via("TX_P", 10.0, 10.0)
        + &track("TX_N", "F.Cu", 0.2, &[(0.0, 11.0), (10.0, 11.0)]) + &track("TX_N", "B.Cu", 0.2, &[(10.0, 11.0), (20.0, 11.0)]) + &via("TX_N", 10.0, 11.0)
        + &zone("GND", "In1.Cu", -5.0, 0.0, 35.0, 30.0) + &zone("GND", "In2.Cu", -5.0, 0.0, 35.0, 30.0) + more;
    let r = shape(&board(FOUR, &body("")), "");
    assert_eq!(rules(&r), ["stitching"]); assert!(r.findings[0].detail.starts_with("2 vias"));
    assert!(shape(&board(FOUR, &body(&via("GND", 11.0, 10.5))), "").findings.is_empty());
    assert_eq!(rules(&shape(&board(FOUR, &body(&via("GND", 15.0, 10.5))), "")), ["stitching"]);
}

/// The copper's own numbers, by hand: 1.89e-5 Ω·mm at 45 °C, 35 µm thick.
const SHEET: f64 = 1.72e-5 * 1.09825 / 0.035;
fn near(a: f64, b: f64, by: f64) -> bool { (a - b).abs() <= by * b.abs() }
/// Volts lost at each pad of the first net, 1 A drawn at the pad `to`, fed at pad 0.
fn lost(b: &extract::Pcb, to: usize) -> (super::supply::Solved, f64) { let s = Copper::with(b, 1, 6_000.0, Left::default()).solve(&[0], &[(to, 1.0)]).expect("solved"); let v = s.lost[&to]; (s, v) }
fn pad_at(r: &str, x: f64, y: f64) -> String { part(r, x, y, &[("1", 0.0, 0.0, "VCC", "power_in")]) }

#[test] fn resistances_are_ohms_law() {
    // a track 0.25 wide between pads 20 mm apart, 0.4 wide: 19.6 mm of it is between them, 78.4 squares
    let one = |extra: &str| board(TWO, &(pad_at("U1", 0.0, 0.0) + &pad_at("U2", 20.0, 0.0) + &track("VCC", "F.Cu", 0.25, &[(0.0, 0.0), (20.0, 0.0)]) + extra));
    let (s, v) = lost(&one(""), 1);
    assert!(near(v, 78.4 * SHEET, 1e-6), "{v}"); assert_eq!((s.hot.len(), s.share[0]), (1, 1.0)); assert!(near(s.hot[0].amps, 1.0, 1e-6));
    // a second way of 39.6 mm takes its share
    let (s, v) = lost(&one(&track("VCC", "F.Cu", 0.25, &[(0.0, 0.0), (0.0, 10.0), (20.0, 10.0), (20.0, 0.0)])), 1);
    let part = 19.6 / (19.6 + 39.6); assert!(near(v, 158.4 * SHEET * part, 1e-6), "{v}"); assert!(near(s.hot[0].amps, 1.0 - part, 1e-6) && near(s.hot.last().unwrap().amps, part, 1e-6));
    // two vias and a track below, 19.4 mm of it between their lands: the barrels are 1.6 mm of a 20 µm wall round a 0.3 mm hole
    let b = board(TWO, &(pad_at("U1", 0.0, 0.0) + &pad_at("U2", 20.0, 0.0) + &via("VCC", 0.0, 0.0) + &via("VCC", 20.0, 0.0) + &track("VCC", "B.Cu", 0.25, &[(0.0, 0.0), (20.0, 0.0)])));
    let (s, v) = lost(&b, 1); let barrel = 1.72e-5 * 1.09825 * 1.6 / (std::f64::consts::PI * 0.32 * 0.02);
    assert!(near(v, 77.6 * SHEET + 2.0 * barrel, 1e-6), "{v}"); assert_eq!(s.hot.iter().filter(|h| h.via).count(), 2);
    // the stackup's copper is the board's: half as thick, twice the loss
    let half = one("(setup (stackup (layer \"F.Cu\" (type \"copper\") (thickness 0.0175)) (layer \"dielectric 1\" (type \"core\") (thickness 1.5)) (layer \"B.Cu\" (type \"copper\") (thickness 0.0175))))");
    assert!(near(lost(&half, 1).1, 156.8 * SHEET, 1e-6)); assert_eq!((half.copper.clone(), half.depth.clone()), (vec![17_500, 17_500], vec![17_500, 1_535_000]));
}

#[test] fn a_zone_is_a_sheet_with_its_necks() {
    // pads as wide as a strip of 40 x 10 mm at its two ends: 39 mm between their edges is 3.9 squares
    let bar = |r: &str, x: f64| format!("(footprint \"x\" (layer \"F.Cu\") (at {x} 5) (property \"Reference\" \"{r}\") (pad \"1\" smd rect (at 0 0) (size 1 10) (layers \"F.Cu\") (net \"VCC\") (pintype \"power_in\")))");
    let ends = bar("U1", 0.0) + &bar("U2", 40.0);
    let b = board(TWO, &(ends.clone() + &zone("VCC", "F.Cu", 0.0, 0.0, 40.0, 10.0)));
    let (s, v) = lost(&b, 1); assert!(near(v, 3.9 * SHEET, 0.02), "{} squares", v / SHEET); assert!(s.share[2] > 0.999);
    // a slot that leaves 1 mm of it for 10 mm: ten squares more, and what the current takes to gather and spread
    let neck = "(zone (net \"VCC\") (layer \"F.Cu\") (filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 40 0) (xy 40 10) (xy 25 10) (xy 25 1) (xy 15 1) (xy 15 10) (xy 0 10))))";
    let v = lost(&board(TWO, &(ends + neck)), 1).1 / SHEET; assert!(v > 12.5 && v < 17.0, "{v} squares");
}

/// A track in a zone of its own net is that zone's copper, not a second sheet on it; one that enters it does so at the edge.
#[test] fn a_track_in_a_zone_is_the_zone() {
    let bar = |r: &str, x: f64| format!("(footprint \"x\" (layer \"F.Cu\") (at {x} 5) (property \"Reference\" \"{r}\") (pad \"1\" smd rect (at 0 0) (size 1 10) (layers \"F.Cu\") (net \"VCC\") (pintype \"power_in\")))");
    let strip = bar("U1", 0.0) + &bar("U2", 40.0) + &zone("VCC", "F.Cu", 0.0, 0.0, 40.0, 10.0);
    let (alone, with) = (lost(&board(TWO, &strip), 1).1, lost(&board(TWO, &(strip + &track("VCC", "F.Cu", 2.0, &[(0.0, 5.0), (40.0, 5.0)]))), 1));
    assert!(near(with.1, alone, 0.02) && with.0.hot.is_empty(), "{} {alone}", with.1);
    // out of the zone at x = 10, then 9.8 mm of track to the pad
    let b = board(TWO, &(bar("U1", 0.0) + &zone("VCC", "F.Cu", 0.0, 0.0, 10.0, 10.0) + &pad_at("U2", 20.0, 5.0) + &track("VCC", "F.Cu", 0.5, &[(5.0, 5.0), (20.0, 5.0)])));
    let (s, v) = lost(&b, 1); let v = v / SHEET; assert_eq!(s.hot.len(), 1); assert!(v > 9.8 / 0.5 + 0.95 && v < 9.8 / 0.5 + 2.6, "{v} squares");
}

/// Two small pads on a wide square plane: the hard case for a grid, whose squares are as large as the pads or larger. The answer is
/// known: a pad and its mirror images in the plane's edges, each spreading by ln(distance) / 2π.
#[test] fn current_spreads_from_a_pad_as_it_should() {
    for (side, pad) in [(20.0f64, 0.4f64), (40.0, 0.4), (60.0, 0.4), (100.0, 0.4), (60.0, 0.8), (60.0, 1.2), (60.0, 2.0), (60.0, 5.0)] {
        let m = side / 2.0 + 0.03; let (a, b) = ((m - 5.0, m), (m + 5.0, m));
        let p = |r: &str, at: (f64, f64)| format!("(footprint \"x\" (layer \"F.Cu\") (at {} {}) (property \"Reference\" \"{r}\") (pad \"1\" smd rect (at 0 0) (size {pad} {pad}) (layers \"F.Cu\") (net \"VCC\") (pintype \"power_in\")))", at.0, at.1);
        let v = lost(&board(TWO, &(p("U1", a) + &p("U2", b) + &zone("VCC", "F.Cu", 0.0, 0.0, side, side))), 1).1 / SHEET;
        // a square pad spreads like a disc of 0.59 of its side
        let near_ln = |x: (f64, f64), s: (f64, f64)| { let mut t = 0.0; for i in -40..=40 { for j in -40..=40 { for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            t += ((2.0 * side * i as f64 + sx * s.0 - x.0).hypot(2.0 * side * j as f64 + sy * s.1 - x.1)).max(0.59 * pad).ln() } } } t };
        let want = ((near_ln(a, b) - near_ln(a, a)) + (near_ln(b, a) - near_ln(b, b))) / std::f64::consts::TAU;
        eprintln!("{side} mm, pads of {pad}: {v:.3} squares, {want:.3} expected"); assert!(near(v, want, 0.08), "{side}, {pad}: {v} squares, {want} expected");
    }
}

#[test] fn declared_currents_give_the_voltage_left_and_the_heat() {
    // U1 makes +3V3; U2 and U3 hang on one 0.25 mm track of 20 mm (43 mΩ)
    let b = board(FOUR, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_out")]) + &part("U2", 20.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_in")]) + &part("U3", 20.0, 5.0, &[("1", 0.0, 0.0, "+3V3", "power_in")])
        + &part("C1", 20.0, 2.0, &[("1", 0.0, 0.0, "+3V3", "passive"), ("2", 1.0, 0.0, "GND", "passive")]) + &track("+3V3", "F.Cu", 0.25, &[(0.0, 0.0), (20.0, 0.0)]) + &track("+3V3", "F.Cu", 2.0, &[(20.0, 0.0), (20.0, 5.0)])));
    assert_eq!(rules(&check(&b, "")), ["supply_currents"]);
    let ok = check(&b, "load U2 +3V3 400\nload U3 +3V3 300");
    assert_eq!(rules(&ok), ["supply_voltages"]); assert_eq!(ok.checked.supplies, 1);
    assert!(ok.findings[0].severity == "info" && ok.findings[0].detail.contains("+3V3 from U1.1: U3 3.270 V (-30 mV), U2 3.270 V (-30 mV)"), "{}", ok.findings[0].detail);
    // both at 1 A: 86 mV and more, under 3 % of 3.3 V; the track carries 2 A
    let r = check(&b, "load U2 +3V3 1000\nload U3 +3V3 1000");
    // (and over it with the least copper a fab may leave)
    assert_eq!(rules(&r), ["supply_heat", "supply_voltages", "supply_drop_worst"]);
    let f = &r.findings[0]; assert!(f.detail.contains("0.25 mm track on F.Cu near (10.000, 0.000) carries 2.00 A") && f.detail.contains("U2 1.00 A, U3 1.00 A"), "{}", f.detail);
    // the width it asks for is one that passes
    let need: f64 = f.detail.split("needs a track ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(super::supply::rise(2.0, (need + 0.005) * 0.035, false) <= 20.0 && super::supply::rise(2.0, (need - 0.02) * 0.035, false) > 20.0, "{need}");
    assert_eq!(rules(&check(&b, "load U2 +3V3 1000\nload U3 +3V3 1000\nlimit drop 2.5\nauto off heat +3V3")), ["supply_drop", "supply_voltages"]);
    assert_eq!(rules(&check(&b, "load U2 +3V3 1000\nload U3 +3V3 1000\nlimit heat 90")), ["supply_voltages", "supply_drop_worst", "supply_heat_worst"]);
    assert_eq!(rules(&check(&b, "load U2 +3V3 1000\nauto off supply")), Vec::<&str>::new());
    let d = check(&b, "load U3 +3V3 3000\nlimit heat 999").findings; let d = &d[0];
    assert!(d.rule == "supply_drop" && d.anchors[0].pin == "U3.1" && d.detail.contains("U3 is left with 3.17 V: 130 mV (3.9 %)"), "{}", d.detail);
    // what is declared wrongly is said, not dropped
    let r = check(&b, "load U9 +3V3 100\nload U2 +5V 100\nload U2 +3V3 lots\nlimit decap\nauto of\nvoltage +3V3 high\nvoltage +9V 9");
    let d = &r.findings.iter().find(|f| f.rule == "rules").unwrap().detail;
    for w in ["load U9", "no net +5V", "line 3", "line 4", "line 5", "line 6", "voltage +9V"] { assert!(d.contains(w), "{w}: {d}") }
}

/// What the ground takes on the way back is lost to the part too. A regulator's ground carries only what does not end in it.
#[test] fn the_way_back_through_ground_counts() {
    // connector, regulator and load in a row, 20 mm apart: wide supply tracks above, one 0.25 mm ground track under them (43 mΩ a piece)
    let row = part("J1", 0.0, 0.0, &[("1", 0.0, 0.0, "+5V", "passive"), ("2", 0.0, 5.0, "GND", "passive"), ("MP", 40.0, 9.0, "GND", "passive")])
        + &part("U1", 20.0, 0.0, &[("1", 0.0, 0.0, "+5V", "power_in"), ("2", 0.0, 5.0, "GND", "power_in"), ("3", 2.0, 0.0, "+3V3", "power_out")])
        + &part("U2", 40.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_in"), ("2", 0.0, 5.0, "GND", "power_in"), ("3", 0.0, 9.0, "GND", "input")])
        + &track("+5V", "F.Cu", 4.0, &[(0.0, 0.0), (20.0, 0.0)]) + &track("+3V3", "F.Cu", 4.0, &[(22.0, 0.0), (40.0, 0.0)]) + &track("GND", "F.Cu", 0.25, &[(0.0, 5.0), (40.0, 5.0)]) + &track("GND", "F.Cu", 0.25, &[(40.0, 5.0), (40.0, 9.0)]);
    let b = board(FOUR, &row);
    let said = |text: &str| { let r = check(&b, &format!("limit heat 999\nlimit drop 90\n{text}")); r.findings.iter().find(|f| f.rule == "supply_voltages").unwrap().detail.clone() };
    // U2's current ends at U1, U1's own at the connector: 42 mV each, as each crosses one piece
    let d = said("load U1 +5V 1000\nload U2 +3V3 1000");
    assert!(d.contains("U1 4.955 V (-45 mV, 42 in GND)") && d.contains("U2 3.255 V (-45 mV, 42 in GND)"), "{d}");
    // said to end at the connector instead, it crosses both pieces
    let d = said("source +3V3 U1.3 J1.2\nload U2 +3V3 1000"); assert!(d.contains("U2 3.21") && d.contains(", 85 in GND"), "{d}");
    // too much of it in the ground: the advice is about the ground; so is the heat
    let r = check(&b, "load U2 +3V3 1000\nlimit drop 1"); let f = r.findings.iter().find(|f| f.rule == "supply_drop").unwrap();
    assert!(f.detail.contains("on the way back, in GND") && f.fix.starts_with("Give U2 a wider way back to GND"), "{f:?}");
    let r = check(&b, "load U2 +3V3 2500"); let f = r.findings.iter().find(|f| f.rule == "supply_heat").unwrap();
    assert!(f.title.starts_with("GND: ") && f.detail.contains("0.25 mm track on F.Cu") && f.detail.contains("carries 2.50 A") && f.detail.contains("Coming back at once: +3V3 2.50 A"), "{f:?}");
    assert!(!rules(&check(&b, "load U2 +3V3 2500\nauto off heat GND")).contains(&"supply_heat"));
}
#[test] fn a_way_back_that_is_not_known_is_said() {
    let feed = |r: &str| part(r, 0.0, 0.0, &[("1", 0.0, 0.0, "VCC", "passive")]);
    let u = part("U1", 20.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_in"), ("2", 0.0, 5.0, "GND", "power_in")]);
    let j = part("J2", 20.0, 8.0, &[("1", 0.0, 0.0, "VCC", "passive"), ("MP", 0.0, 5.0, "GND", "passive")]);
    let gnd = part("J1", 0.0, 5.0, &[("2", 0.0, 0.0, "GND", "passive")]);
    let b = board(TWO, &(feed("F1") + &gnd + &u + &j + &track("VCC", "F.Cu", 1.0, &[(0.0, 0.0), (20.0, 0.0), (20.0, 8.0)]) + &track("GND", "B.Cu", 1.0, &[(0.0, 5.0), (20.0, 5.0)]) + &via("GND", 0.0, 5.0) + &via("GND", 20.0, 5.0)));
    let said = |text: &str| check(&b, &format!("limit heat 999\n{text}")).findings.iter().map(|f| f.detail.clone()).collect::<Vec<_>>().join(" / ");
    let d = said("source VCC F1.1\nload U1 VCC 500"); assert!(d.contains("not counted: say where it ends with `source VCC F1.1 REF.PAD`"), "{d}");
    let d = said("source VCC F1.1 J1.2\nload U1 VCC 500\nload J2 VCC 500"); assert!(d.contains("U1 -17 mV, 7 in GND") && d.contains("the way back is not known for J2"), "{d}");
    let d = said("source VCC F1.1 J9.2\nload U1 VCC 500"); assert!(d.contains("no pad J9.2"), "{d}");
}
/// A converter's coil has no ground: its current goes back to the part that drives it.
#[test] fn a_coils_way_back_is_its_converters() {
    let b = board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "SW", "output"), ("2", 0.0, 5.0, "GND", "power_in"), ("3", 0.0, 8.0, "GND", "input")]) + &part("L1", 5.0, 0.0, &[("1", 0.0, 0.0, "SW", "passive"), ("2", 2.0, 0.0, "+5V", "passive")])
        + &part("U2", 20.0, 0.0, &[("1", 0.0, 0.0, "+5V", "power_in"), ("2", 0.0, 5.0, "GND", "power_in")]) + &track("SW", "F.Cu", 1.0, &[(0.0, 0.0), (5.0, 0.0)]) + &track("+5V", "F.Cu", 4.0, &[(7.0, 0.0), (20.0, 0.0)]) + &track("GND", "F.Cu", 0.25, &[(0.0, 5.0), (20.0, 5.0)])));
    let r = check(&b, "load U2 +5V 1000\nlimit heat 999"); let d = &r.findings.iter().find(|f| f.rule == "supply_voltages").unwrap().detail;
    assert!(d.contains("+5V from L1.2 (taken to be its source): U2 4.95") && d.contains("42 in GND"), "{d}");
}

/// A part that makes a supply and uses it draws through its other pins.
#[test] fn a_part_may_feed_itself() {
    let b = board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "+1V8", "power_out"), ("2", 20.0, 0.0, "+1V8", "power_in")]) + &track("+1V8", "F.Cu", 0.25, &[(0.0, 0.0), (20.0, 0.0)])));
    let r = check(&b, "load U1 +1V8 1000"); assert!(r.findings.iter().any(|f| f.rule == "supply_voltages" && f.detail.contains("U1 1.758 V (-42 mV)")), "{:?}", r.findings);
}

/// Where a supply is fed is only guessed when one place is likely: a filter's coil or one of two connectors is not it.
#[test] fn a_feed_is_guessed_only_when_it_is_clear() {
    let u = |kind: &str| part("U1", 10.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_in"), ("2", 0.0, 3.0, "OTHER", kind)]) + &track("VCC", "F.Cu", 1.0, &[(0.0, 0.0), (20.0, 0.0)]);
    let coil = |x: f64| part("L1", x, 0.0, &[("1", 0.0, 0.0, "VCC", "passive"), ("2", 0.0, 3.0, "OTHER", "passive")]);
    let says = |body: String, what: &str| { let r = check(&board(TWO, &body), "load U1 VCC 100"); let all: String = r.findings.iter().map(|f| f.detail.clone()).collect(); assert!(all.contains(what), "{what}: {all}") };
    says(u("output") + &coil(0.0) + &pad_at("J1", 20.0, 0.0), "VCC from L1.1 (taken to be its source)"); // a converter's
    says(u("output") + &coil(0.0) + &pad_at("J1", 20.0, 0.0) + &part("C1", 5.0, 0.0, &[("1", 0.0, 3.0, "OTHER", "passive"), ("2", 0.0, 4.0, "GND", "passive")]), "VCC from J1.1"); // a filter's: a capacitor stands behind it
    says(u("power_in") + &coil(0.0) + &pad_at("J1", 20.0, 0.0), "VCC from J1.1"); // the coil filters U1's other supply
    says(u("power_in") + &pad_at("J1", 0.0, 0.0) + &pad_at("J2", 20.0, 0.0), "source VCC REF.PAD");
    says(u("power_in") + &pad_at("FB1", 0.0, 0.0), "source VCC REF.PAD");
    // and before any current is given, the note names such a supply and asks for the line; with it, only for the currents
    let b = board(TWO, &(u("power_in") + &pad_at("FB1", 0.0, 0.0))); let asks = |text: &str| check(&b, text).findings.iter().find(|f| f.rule == "supply_currents").map(|f| (f.detail.contains("Supplies: VCC, OTHER."), f.detail.contains("not clear what feeds VCC, OTHER")));
    assert_eq!(asks(""), Some((true, true))); assert!(asks("source VCC FB1.1\nsource OTHER U1.2").is_some_and(|(_, unclear)| !unclear));
}

/// A part's pins are not joined through the part: current for another load does not take a short cut through it.
#[test] fn a_load_is_not_a_wire() {
    let b = board(TWO, &(pad_at("J1", 0.0, 0.0) + &part("U1", 10.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_in"), ("2", 10.0, 0.0, "VCC", "power_in")]) + &pad_at("U2", 30.0, 0.0)
        + &track("VCC", "F.Cu", 0.25, &[(0.0, 0.0), (10.0, 0.0)]) + &track("VCC", "F.Cu", 0.25, &[(20.0, 0.0), (30.0, 0.0)])));
    let r = check(&b, "load U2 VCC 100"); assert_eq!(rules(&r).iter().filter(|r| **r == "not_checked").count(), 1); assert_eq!(r.checked.supplies, 0);
    // fed from the connector, for want of anything better; the voltage is not known, so the loss is held to 100 mV
    let r = check(&b, "load U1 VCC 5000\nlimit heat 999"); let d = r.findings.iter().find(|f| f.rule == "supply_drop").unwrap();
    assert!(d.detail.contains("J1.1") && d.detail.contains("voltage is not known"), "{}", d.detail);
    assert!(!rules(&check(&b, "load U1 VCC 5000\nlimit heat 999\nvoltage VCC 12")).contains(&"supply_drop"));
}

#[test] fn voltages_by_name() {
    for (n, v) in [("+3V3", 3.3), ("+5V", 5.0), ("/Power/+3.3V", 3.3), ("VDD_1V8", 1.8), ("+12V", 12.0), ("VCC3V3_A", 3.3), ("0V9", 0.9), ("+1V05", 1.05), ("+3V3_USB2", 3.3)] { assert_eq!(derive::named_volts(n), Some(v), "{n}") }
    for n in ["VCC", "VBUS", "VDD33", "V5", "+VSW", "USB2", "0V"] { assert_eq!(derive::named_volts(n), None, "{n}") }
}

#[test] fn unfilled_zones_are_said_and_the_checks_can_be_turned_off() {
    let body = supplied(12.0) + "(zone (net \"GND\") (layer \"B.Cu\") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))))";
    let r = check(&board(TWO, &body), "");
    assert_eq!(rules(&r), ["not_checked"]); assert!(r.findings[0].detail.contains("not filled"));
    let b = board(TWO, &supplied(12.0));
    assert!(check(&b, "auto off").idle());
    for off in ["auto off decap", "auto off decap U1", "auto off decap +3V3", "auto off decap /+3V3", "limit decap 12.5"] { assert!(check(&b, &format!("auto off supply\n{off}")).findings.is_empty(), "{off}") }
    assert_eq!(rules(&check(&b, "auto off supply\nauto off decap U2")), ["decoupling", "rules"], "there is no U2, which is said");
    assert!(check(&board(TWO, &track("A", "F.Cu", 0.2, &[(0.0, 0.0), (1.0, 0.0)])), "").idle());
}

#[test] fn pairs_and_grounds_by_name() {
    let names = |p: &str, n: &str| !check(&board(TWO, &(track(p, "F.Cu", 0.2, &[(0.0, 0.0), (9.0, 0.0)]) + &track(n, "F.Cu", 0.2, &[(0.0, 1.0), (9.0, 1.0)]))), "").idle();
    for (p, n) in [("USB_D+", "USB_D-"), ("/U1D+", "/U1D-"), ("/usb/D+", "/usb/D-"), ("USB_DP", "USB_DM"), ("USBDP", "USBDN"), ("/HDMI_TX0_P", "/HDMI_TX0_N"), ("Net-(J1-D+)", "Net-(J1-D-)"), ("ETH_TXP", "ETH_TXN"), ("CLK_P", "CLK_N"), ("LANE0_P", "LANE0_N")] { assert!(names(p, n), "{p} {n}") }
    for (p, n) in [("IN+", "IN-"), ("VOUT+", "VOUT-"), ("LED+", "LED-"), ("/ISENSE_P", "/ISENSE_N"), ("BAT+", "BAT-"), ("STOP", "STON"), ("USB_D+", "USB_D"), ("AMP", "AMN")] { assert!(!names(p, n), "{p} {n}") }
    for g in ["GND", "/x/AGND", "GNDA", "VSS", "0V"] { assert!(is_ground(g), "{g}") }
    assert!(!is_ground("/GND_x/SIG") && !is_ground("+5V"));
}

/// A rules file as Windows editors leave it: a byte-order mark, CRLF, UTF-16 from a PowerShell redirect.
#[test] fn a_rules_file_from_windows_reads_the_same() {
    let text = "load U1 +3V3 120\r\nlimit decap 4\r\n";
    let want = Settings::read("load U1 +3V3 120\nlimit decap 4\n"); assert!(want.1.is_empty() && want.0.decap == 4_000_000);
    let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    let bom: Vec<u8> = [0xEF, 0xBB, 0xBF].into_iter().chain(text.bytes()).collect();
    for b in [text.as_bytes().to_vec(), le, bom] { assert_eq!(Settings::read(&super::decode(&b)), want) }
    // and the hand-written rules' reader passes over these lines
    assert!(extract::rules(&mut board(TWO, &supplied(3.0)), text).is_empty());
}

/// `BOARD_CHECKS=<folder>`: what the checks say of every .kicad_pcb in it, for setting the default limits by real boards; with
/// `BOARD_FAB=<fab>`, held against that fab's stackups.
#[test] fn boards_of_a_folder() {
    let Some(dir) = std::env::var_os("BOARD_CHECKS") else { return };
    let fab = std::env::var("BOARD_FAB").ok().map(|id| super::made::Fab::of(crate::fab::store::baseline(&id).expect("a fab"), false, None));
    let mut ps: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "kicad_pcb")).collect();
    ps.sort();
    for p in ps {
        let bytes = std::fs::read(&p).unwrap(); let t = std::time::Instant::now();
        let Some(b) = extract::pcb(&bytes) else { eprintln!("{}: not a board", p.display()); continue };
        let read = t.elapsed(); let r = check_for(&b, &super::rules_text(&p).ok().flatten().unwrap_or_default(), fab.as_ref());
        eprintln!("\n== {} ({} layers) read {read:?} checked {:?} {:?}", p.file_name().unwrap().to_string_lossy(), b.layers.len(), t.elapsed() - read, r.checked);
        for f in &r.findings { eprintln!("  {} {} | {} | {} | {}", f.severity, f.rule, f.title, f.detail, f.fix) }
    }
}
#[test] fn names_read_as_kicad_shows_them() {
    assert_eq!([both("USB_D+", "USB_D-"), both("CANH", "CANL"), both("TXP_1", "TXN_1"), both("P", "N")], ["USB_D+/-", "CANH/L", "TXP_1 / TXN_1", "P / N"]);
    // a slash in a net's name is "{slash}" in the file: shown as a slash, found by either, and the anchor keeps the file's
    let b = board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "/A{slash}VDD", "power_in"), ("2", 0.0, 5.0, "GND", "power_in")]) + &part("J1", 9.0, 0.0, &[("1", 0.0, 0.0, "/A{slash}VDD", "passive")])));
    let r = check(&b, "auto off supply"); let x = &r.findings[0];
    assert!(x.title == "U1: no decoupling capacitor on A/VDD" && !x.detail.contains("{slash}") && x.anchors[0].net == "/A{slash}VDD", "{x:?}");
    for n in ["A/VDD", "A{slash}VDD", "/A/VDD"] { assert!(rules(&check(&b, &format!("auto off supply\nauto off decap {n}"))).is_empty(), "{n}") }
}
#[test] fn a_hair_over_a_limit_is_within_it() { assert_eq!([10_000_000, 10_040_000, 10_060_000, 9_000_000].map(|v| over(v, 10_000_000)), [false, false, true, false]); }
