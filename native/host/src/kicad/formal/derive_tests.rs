//! The board checks on small boards written here, each with one thing wrong (or nothing).
use super::derive::{check, is_ground, Report, Settings};
use super::extract;

fn board(layers: &str, body: &str) -> extract::Pcb {
    let text = format!("(kicad_pcb (version 20241229) (generator \"pcbnew\") (general (thickness 1.6)) (layers {layers}) (net 0 \"\")\n{body}\n)");
    extract::pcb(text.as_bytes()).expect("a board")
}
const TWO: &str = r#"(0 "F.Cu" signal) (2 "B.Cu" signal)"#;
const FOUR: &str = r#"(0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)"#;

/// A part at a place: its pads as (number, x, y, net, pin type), on the front.
fn part(r: &str, x: f64, y: f64, pads: &[(&str, f64, f64, &str, &str)]) -> String {
    let ps: String = pads.iter().map(|(n, px, py, net, ty)| format!("(pad \"{n}\" smd rect (at {px} {py}) (size 0.4 0.4) (layers \"F.Cu\" \"F.Mask\") (net \"{net}\") (pintype \"{ty}\"))")).collect();
    format!("(footprint \"x\" (layer \"F.Cu\") (at {x} {y}) (property \"Reference\" \"{r}\" (at 0 0)) {ps})\n")
}
fn track(net: &str, layer: &str, w: f64, ps: &[(f64, f64)]) -> String {
    ps.windows(2).map(|p| format!("(segment (start {} {}) (end {} {}) (width {w}) (layer \"{layer}\") (net \"{net}\"))\n", p[0].0, p[0].1, p[1].0, p[1].1)).collect()
}
fn via(net: &str, x: f64, y: f64) -> String { format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"{net}\"))\n") }
fn zone(net: &str, layer: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("(zone (net \"{net}\") (layer \"{layer}\") (filled_polygon (layer \"{layer}\") (pts (xy {x0} {y0}) (xy {x1} {y0}) (xy {x1} {y1}) (xy {x0} {y1}))))\n")
}
fn rules(r: &Report) -> Vec<&str> { r.findings.iter().map(|f| f.rule.as_str()).collect() }

/// U1's supply pin at (10, 10), a capacitor `gap` mm along a track to its right.
fn supplied(gap: f64) -> String {
    part("U1", 10.0, 10.0, &[("1", 0.0, 0.0, "/+3V3", "power_in"), ("2", 0.0, 2.0, "GND", "power_in")])
        + &part("C1", 10.0 + gap, 10.0, &[("1", 0.0, 0.0, "/+3V3", "passive"), ("2", 0.0, 1.0, "GND", "passive")])
        + &track("/+3V3", "F.Cu", 0.2, &[(10.0, 10.0), (10.0 + gap, 10.0)])
}

#[test] fn a_capacitor_is_measured_along_the_copper() {
    let near = check(&board(TWO, &supplied(3.0)), "");
    assert!(near.findings.is_empty(), "{:?}", near.findings); assert_eq!(near.checked.pins, 1);
    let far = check(&board(TWO, &supplied(12.0)), "");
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
    // the connector's own supply pin asks for none
    assert_eq!(rules(&r), ["decoupling"]); assert!(r.findings[0].title.starts_with("U1: no decoupling capacitor on VDD"));
    // a capacitor between two supplies is not one to ground
    let between = part("C1", 11.0, 10.0, &[("1", 0.0, 0.0, "VDD", "passive"), ("2", 1.0, 0.0, "VCC", "passive")]);
    assert_eq!(rules(&check(&board(TWO, &(u.clone() + &feed + &between)), "")), ["decoupling"]);
    // the capacitor is there, its track is not: said once, as not checked
    let c = part("C1", 11.0, 10.0, &[("1", 0.0, 0.0, "VDD", "passive"), ("2", 1.0, 0.0, "GND", "passive")]);
    let r = check(&board(TWO, &(u + &feed + &c)), "");
    assert_eq!(rules(&r), ["not-checked"]); assert_eq!(r.findings[0].severity, "info");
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
fn pair(under: &str, extra: f64) -> String {
    part("J1", 0.0, 10.0, &[("1", 0.0, 0.0, "USB_D+", "passive"), ("2", 0.0, 0.6, "USB_D-", "passive")]) + &part("U1", 30.0, 10.0, &[("1", 0.0, 0.0, "USB_D+", "bidirectional"), ("2", 0.0, 0.6, "USB_D-", "bidirectional")])
        + &track("USB_D+", "F.Cu", 0.2, &[(0.0, 10.0), (15.0, 10.0), (30.0, 10.0)]) + &if extra > 0.0 { track("USB_D-", "F.Cu", 0.2, &[(0.0, 10.6), (15.0, 10.6), (15.0, 10.6 + extra), (15.4, 10.6 + extra), (15.4, 10.6), (30.0, 10.6)]) } else { track("USB_D-", "F.Cu", 0.2, &[(0.0, 10.6), (30.0, 10.6)]) }
        + under
}
#[test] fn a_pair_needs_a_plane_that_runs_on() {
    let whole = zone("GND", "B.Cu", -5.0, 0.0, 35.0, 30.0);
    let r = check(&board(TWO, &pair(&whole, 0.0)), "");
    assert!(r.findings.is_empty(), "{:?}", r.findings); assert_eq!(r.checked.pairs, 1);
    // a slot of 6 mm under the pair
    let gap = zone("GND", "B.Cu", -5.0, 0.0, 12.0, 30.0) + &zone("GND", "B.Cu", 18.0, 0.0, 35.0, 30.0);
    let r = check(&board(TWO, &pair(&gap, 0.0)), "");
    assert_eq!(rules(&r), ["return-path"]);
    // the pair is reported whole, once: the longer side's stretch (one piece of D-, two of D+ on either side of x = 15)
    assert!(r.findings[0].detail.contains(" runs 6.0 mm") || r.findings[0].detail.contains(" runs 6.1 mm"), "{}", r.findings[0].detail);
    // a hair's gap between two supplies' planes is short, and still the end of the plane
    let split = zone("GND", "B.Cu", -5.0, 0.0, 9.0, 30.0) + &zone("+5V", "B.Cu", 9.3, 0.0, 35.0, 30.0);
    let r = check(&board(TWO, &pair(&split, 0.0)), "");
    assert_eq!(rules(&r), ["return-path"]); assert!(r.findings[0].title.ends_with("crosses a split in its plane") && (r.findings[0].anchors[0].x - 9.3).abs() < 0.2);
    // the plane two layers down is not next to the track
    assert_eq!(rules(&check(&board(FOUR, &pair(&zone("GND", "In2.Cu", -5.0, 0.0, 35.0, 30.0), 0.0)), "")), ["return-path"]);
}

#[test] fn a_pairs_sides_are_compared_between_its_two_ends() {
    let g = zone("GND", "B.Cu", -5.0, 0.0, 35.0, 30.0);
    let r = check(&board(TWO, &pair(&g, 3.0)), "");
    assert_eq!(rules(&r), ["skew"]); assert!(r.findings[0].detail.contains("6.0 mm apart"), "{}", r.findings[0].detail);
    assert!(check(&board(TWO, &pair(&g, 3.0)), "limit skew 7").findings.is_empty());
    assert!(check(&board(TWO, &pair(&g, 3.0)), "auto off skew USB_D-").findings.is_empty());
    // a stub off one side is copper, not length
    assert!(check(&board(TWO, &(pair(&g, 0.0) + &track("USB_D+", "F.Cu", 0.2, &[(15.0, 10.0), (15.0, 2.0)]))), "").findings.is_empty());
}

#[test] fn a_pair_that_changes_plane_wants_a_ground_via() {
    let body = |more: &str| part("J1", 0.0, 10.0, &[("1", 0.0, 0.0, "TX_P", "passive"), ("2", 0.0, 1.0, "TX_N", "passive")])
        + &track("TX_P", "F.Cu", 0.2, &[(0.0, 10.0), (10.0, 10.0)]) + &track("TX_P", "B.Cu", 0.2, &[(10.0, 10.0), (20.0, 10.0)]) + &via("TX_P", 10.0, 10.0)
        + &track("TX_N", "F.Cu", 0.2, &[(0.0, 11.0), (10.0, 11.0)]) + &track("TX_N", "B.Cu", 0.2, &[(10.0, 11.0), (20.0, 11.0)]) + &via("TX_N", 10.0, 11.0)
        + &zone("GND", "In1.Cu", -5.0, 0.0, 35.0, 30.0) + &zone("GND", "In2.Cu", -5.0, 0.0, 35.0, 30.0) + more;
    let r = check(&board(FOUR, &body("")), "");
    assert_eq!(rules(&r), ["stitching"]); assert!(r.findings[0].detail.starts_with("2 vias"));
    assert!(check(&board(FOUR, &body(&via("GND", 11.0, 10.5))), "").findings.is_empty());
    assert_eq!(rules(&check(&board(FOUR, &body(&via("GND", 15.0, 10.5))), "")), ["stitching"]);
}

#[test] fn declared_currents_are_drawn_together() {
    // U1 makes +3V3; U2 and U3 hang on one 0.254 mm track (900 mA outside, half that inside), both ends in reach
    let body = |layer: &str| part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_out")]) + &part("U2", 20.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_in")]) + &part("U3", 20.0, 5.0, &[("1", 0.0, 0.0, "+3V3", "power_in")])
        + &part("C1", 20.0, 2.0, &[("1", 0.0, 0.0, "+3V3", "passive"), ("2", 1.0, 0.0, "GND", "passive")])
        + &if layer == "F.Cu" { track("+3V3", "F.Cu", 0.254, &[(0.0, 0.0), (20.0, 0.0)]) } else { track("+3V3", "F.Cu", 2.0, &[(0.0, 0.0), (2.0, 0.0)]) + &via("+3V3", 2.0, 0.0) + &track("+3V3", layer, 0.254, &[(2.0, 0.0), (18.0, 0.0)]) + &via("+3V3", 18.0, 0.0) + &track("+3V3", "F.Cu", 2.0, &[(18.0, 0.0), (20.0, 0.0)]) }
        + &track("+3V3", "F.Cu", 2.0, &[(20.0, 0.0), (20.0, 5.0)]);
    let b = board(FOUR, &body("F.Cu"));
    assert_eq!(rules(&check(&b, "")), ["supply-currents"]);
    let ok = check(&b, "load U2 +3V3 500\nload U3 +3V3 400");
    assert!(ok.findings.is_empty(), "{:?}", ok.findings); assert_eq!(ok.checked.supplies, 1);
    // either alone is carried, both are not
    let r = check(&b, "load U2 +3V3 500\nload U3 +3V3 500");
    assert_eq!(rules(&r), ["supply-copper"]); assert!(r.findings[0].detail.contains("carries 900 mA"), "{}", r.findings[0].detail);
    assert_eq!((r.findings[0].anchors[0].x, r.findings[0].anchors[0].y), (10.0, 0.0));
    let inner = board(FOUR, &body("In1.Cu"));
    assert!(check(&inner, "load U2 +3V3 450").findings.is_empty());
    assert!(check(&inner, "load U2 +3V3 451").findings[0].detail.contains("carries 450 mA"));
    // what is declared wrongly is said, not dropped
    let r = check(&b, "load U9 +3V3 100\nload U2 +5V 100\nload U2 +3V3 lots\nlimit decap\nauto of");
    assert_eq!(r.findings.iter().filter(|f| f.rule == "rules").count(), 1);
    let d = &r.findings.iter().find(|f| f.rule == "rules").unwrap().detail;
    for w in ["load U9", "no net +5V", "line 3", "line 4", "line 5"] { assert!(d.contains(w), "{w}: {d}") }
}

#[test] fn unfilled_zones_are_said_and_the_checks_can_be_turned_off() {
    let body = supplied(12.0) + "(zone (net \"GND\") (layer \"B.Cu\") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))))";
    let r = check(&board(TWO, &body), "");
    assert_eq!(rules(&r), ["not-checked"]); assert!(r.findings[0].detail.contains("not filled"));
    let b = board(TWO, &supplied(12.0));
    assert!(check(&b, "auto off").idle());
    for off in ["auto off decap", "auto off decap U1", "auto off decap +3V3", "auto off decap /+3V3", "limit decap 12.5"] { assert!(check(&b, off).findings.is_empty(), "{off}") }
    assert_eq!(check(&b, "auto off decap U2").findings.len(), 1);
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

/// `BOARD_CHECKS=<folder>`: what the checks say of every .kicad_pcb in it, for setting the default limits by real boards.
#[test] fn boards_of_a_folder() {
    let Some(dir) = std::env::var_os("BOARD_CHECKS") else { return };
    let mut ps: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "kicad_pcb")).collect();
    ps.sort();
    for p in ps {
        let bytes = std::fs::read(&p).unwrap(); let t = std::time::Instant::now();
        let Some(b) = extract::pcb(&bytes) else { eprintln!("{}: not a board", p.display()); continue };
        let read = t.elapsed(); let r = check(&b, &super::rules_text(&p).unwrap_or_default());
        eprintln!("\n== {} ({} layers) read {read:?} checked {:?} {:?}", p.file_name().unwrap().to_string_lossy(), b.layers.len(), t.elapsed() - read, r.checked);
        for f in &r.findings { eprintln!("  {} {} | {} | {}", f.severity, f.rule, f.title, f.detail) }
    }
}
