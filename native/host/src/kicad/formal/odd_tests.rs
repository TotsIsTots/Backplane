//! Boards nobody would draw, and some that only look so: broken numbers, KiCad 5's format, odd pads, names that mislead. The checks run
//! inside the hub, so none of these may end them, use up the memory or go on for ever; and what is not checked has to be said.
use super::derive::{self, check, supply_name, wanted, Report};
use super::derive_tests::{board, part, rules, track, zone, FOUR, SIX, TWO};
use super::extract::{self, Clock, FAR};
use super::spread::Left;
use super::supply::Copper;
use std::time::Duration;

fn via(net: &str, x: f64, y: f64, layers: &str) -> String { format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers {layers}) (net \"{net}\"))\n") }
const ALL: &str = "\"F.Cu\" \"B.Cu\"";
fn detail<'a>(r: &'a Report, rule: &str) -> &'a str { r.findings.iter().find(|f| f.rule == rule).map_or("", |f| &f.detail) }
/// A supply from a connector to a chip through a zone, a pair and a clock over ground.
fn whole() -> String {
    part("J1", 10.0, 10.0, &[("1", 0.0, 0.0, "+5V", "passive"), ("2", 0.0, 3.0, "GND", "passive")]) + &part("U1", 40.0, 10.0, &[("1", 0.0, 0.0, "+5V", "power_in"), ("2", 0.0, 3.0, "GND", "power_in"), ("3", 2.0, 0.0, "USB_D+", "bidirectional"), ("4", 2.0, 0.6, "USB_D-", "bidirectional"), ("5", 2.0, 2.0, "CLK", "output")])
        + &part("C1", 38.0, 10.0, &[("1", 0.0, 0.0, "+5V", "passive"), ("2", 0.0, 3.0, "GND", "passive")]) + &part("U2", 60.0, 10.0, &[("1", 0.0, 0.0, "USB_D+", "bidirectional"), ("2", 0.0, 0.6, "USB_D-", "bidirectional"), ("3", 0.0, 2.0, "CLK", "input")])
        + &track("+5V", "F.Cu", 0.5, &[(10.0, 10.0), (15.0, 10.0)]) + &zone("+5V", "F.Cu", 14.0, 8.0, 41.0, 11.0) + &track("USB_D+", "F.Cu", 0.2, &[(42.0, 10.0), (60.0, 10.0)]) + &track("USB_D-", "F.Cu", 0.2, &[(42.0, 10.6), (60.0, 10.6)])
        + &track("CLK", "F.Cu", 0.2, &[(42.0, 12.0), (60.0, 12.0)]) + &via("GND", 10.0, 13.0, ALL) + &via("GND", 40.0, 13.0, ALL) + &zone("GND", "B.Cu", 0.0, 0.0, 70.0, 20.0) + "(gr_rect (start 0 0) (end 70 20) (layer \"Edge.Cuts\"))\n"
}
/// (The impedances take the most time, and are not what most of these are about.)
const LIGHT: &str = "auto off impedance\nauto off tolerance\n";
const LOAD: &str = "load U1 +5V 500\nauto off impedance\nauto off tolerance\n";

#[test] fn a_place_far_off_the_page_is_said_and_ends_nothing() {
    let sound = check(&board(TWO, &whole()), LOAD);
    assert!(sound.checked.supplies == 1 && sound.checked.pairs == 1 && !detail(&sound, "not_checked").contains("farther"), "{:?}", sound.findings);
    for far in ["1000000000000", "-99999999999999999999999999999999999999999999", "2147.5"] {
        let b = board(TWO, &whole().replace("(xy 41 8)", &format!("(xy {far} {far})")));
        assert_eq!(b.odd, 1, "{far}"); assert!(b.model.board.fills.iter().flat_map(|f| &f.poly).all(|p| p.x.abs() <= FAR && p.y.abs() <= FAR));
        assert!(detail(&check(&b, LOAD), "not_checked").contains("1 place in the file lies farther out"), "{far}");
    }
    for (was, is) in [("(size 0.4 0.4)", "(size -3 1e9)"), ("(width 0.2)", "(width -0.2)"), ("(width 0.5)", "(width 99999999999)"), ("(size 0.6)", "(size 88888888888)"), ("(thickness 1.6)", "(thickness -1)"), ("(at 40 10)", "(at 99999999 10 nan)")] { let _ = check(&board(TWO, &whole().replace(was, is)), LOAD); }
}
/// A sliver of copper from one corner of a large board to the other: its squares are counted by its box.
#[test] fn a_thin_zone_takes_no_more_squares_than_there_is_room_for() {
    let sliver = "(zone (net \"V\") (layer \"F.Cu\") (filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 1000 999.7) (xy 1000 1000) (xy 0 0.3))))\n";
    let b = board(TWO, sliver); let c = Copper::with(&b, 1, 80_000.0, Left::default());
    assert!(c.sheets[0].nx * c.sheets[0].ny < 4_100_000, "{} x {}", c.sheets[0].nx, c.sheets[0].ny);
}
#[test] fn a_board_of_one_layer_has_no_layer_under_it() {
    let sw = |n: &str, x: f64, y: f64, net: &str, ty: &str, what: &str| format!("(pad \"{n}\" smd rect (at {x} {y}) (size 0.5 0.5) (layers \"F.Cu\") (net \"{net}\") (pintype \"{ty}\") (pinfunction \"{what}\"))");
    let chip = format!("(footprint \"x\" (layer \"F.Cu\") (at 10 10) (property \"Reference\" \"U1\" (at 0 0)) {}{}{})\n", sw("1", 0.0, 0.0, "VIN", "power_in", "VIN"), sw("2", 2.0, 0.0, "SW", "output", "SW"), sw("3", 0.0, 2.0, "GND", "power_in", "GND"));
    let body = chip + &part("L1", 15.0, 10.0, &[("1", 0.0, 0.0, "SW", "passive"), ("2", 3.0, 0.0, "+3V3", "passive")]) + &part("C1", 2.0, 10.0, &[("1", 0.0, 0.0, "VIN", "passive"), ("2", 0.0, 2.0, "GND", "passive")]);
    for layers in [r#"(0 "F.Cu" signal)"#, TWO] { assert_eq!(check(&board(layers, &body), "").checked.loops, 1, "{layers}") }
}

/// KiCad 5's board of `whole`: modules, a zone's layer said once, arcs by their centre, no pin types, nets by number.
#[test] fn a_board_of_kicad_5_is_read() {
    let five = whole().replace("(footprint \"x\"", "(module x").replace("(filled_polygon (layer \"F.Cu\")", "(filled_polygon").replace("(filled_polygon (layer \"B.Cu\")", "(filled_polygon");
    let five = untyped(&five);
    let (new, old) = (board(TWO, &whole()), board(TWO, &five));
    assert_eq!((old.pads.len(), old.refs.clone(), old.model.board.fills.clone()), (new.pads.len(), new.refs.clone(), new.model.board.fills.clone()));
    let r = check(&old, LIGHT);
    assert!(!rules(&r).contains(&"return_path") && r.checked.pairs == 1, "{:?}", r.findings);
    assert!(detail(&r, "not_checked").contains("KiCad 5 did not write it"), "{:?}", r.findings);
    // a quarter circle round (10, 10), from (20, 10) down to (10, 20)
    let b = board(TWO, "(gr_arc (start 10 10) (end 20 10) (angle 90) (layer Edge.Cuts) (width 0.1))");
    let last = b.edges.last().unwrap().1; assert!((last.x - 10_000_000).abs() < 1000 && (last.y - 20_000_000).abs() < 1000, "{last:?}");
}
/// The body without its pin types.
fn untyped(s: &str) -> String { let mut out = s.to_string(); while let Some(i) = out.find(" (pintype") { let n = out[i..].find(')').unwrap(); out.replace_range(i..i + n + 1, ""); } out }

#[test] fn a_pads_copper_is_where_it_lies() {
    let pad = |more: &str, layers: &str| format!("(footprint \"x\" (layer \"F.Cu\") (at 10 10) (property \"Reference\" \"U1\" (at 0 0)) (pad \"1\" thru_hole custom (at 0 0 90) (size 1 1) {more} (layers {layers}) (net \"V\")))\n");
    let joined = |more: &str, layers: &str, on: &str, at: (f64, f64)| { let b = board(FOUR, &(pad(more, layers) + &part("U2", 30.0, 10.0, &[("1", 0.0, 0.0, "V", "")]).replace("\"F.Cu\" \"F.Mask\"", "\"*.Cu\"") + &track("V", on, 0.2, &[at, (30.0, 10.0)]))); Copper::with(&b, 1, 6000.0, Left::default()).reached(&[0]).len() == 2 };
    assert!(joined("", "\"F.Cu\"", "F.Cu", (10.0, 10.0)) && !joined("", "\"F.Cu\"", "F.Cu", (10.0, 7.0)));
    // turned a quarter: what lies to the right in the pad lies above it on the board
    for more in ["(drill 0.6 (offset 3 0))", "(primitives (gr_poly (pts (xy 0 -0.4) (xy 3.5 -0.4) (xy 3.5 0.4) (xy 0 0.4)) (width 0)))", "(primitives (gr_line (start 0 0) (end 3 0) (width 0.8)))"] { assert!(joined(more, "\"F.Cu\"", "F.Cu", (10.0, 7.0)) && !joined(more, "\"F.Cu\"", "F.Cu", (10.0, 13.0)), "{more}") }
    assert!(joined("", "\"F&B.Cu\"", "B.Cu", (10.0, 10.0)) && !joined("", "\"F.Cu\"", "B.Cu", (10.0, 10.0)));
}

#[test] fn what_a_part_is_goes_by_more_than_its_first_letter() {
    let feeds = |r: &str, ty: &str| { let b = board(TWO, &whole().replace("\"J1\"", &format!("\"{r}\"")).replacen("\"passive\"", &format!("\"{ty}\""), 1)); let r = check(&b, LOAD); (r.checked.supplies, detail(&r, "rules").contains("not clear what feeds it")) };
    assert_eq!(feeds("X1", "passive"), (1, false), "a connector"); assert_eq!(feeds("X1", "power_in"), (0, true), "an oscillator feeds nothing");
    // a chip by any name has a clock on its pin that nobody named
    let clocks = |r: &str| check(&board(TWO, &whole().replace("\"U1\"", &format!("\"{r}\"")).replace("\"CLK\"", "\"Net-(U1-Pad5)\"").replace("(pintype \"output\")", "(pintype \"output\") (pinfunction \"MCLK\")")), LIGHT).checked.fast;
    for r in ["U1", "IC1", "PS2", "VR1", "A1"] { assert_eq!(clocks(r), 1, "{r}") }
    for (n, is) in [("CLK_25MHZ", 1), ("SPI_CLK_FLASH", 1), ("ETH_REFCLK", 1), ("CLK_EN", 0), ("PCIE_CLKREQ", 0), ("SWCLK", 0), ("DATA", 0)] { assert_eq!(check(&board(TWO, &whole().replace("\"CLK\"", &format!("\"{n}\""))), LIGHT).checked.fast, is, "{n}") }
}
#[test] fn a_nets_own_name_says_what_it_is_before_its_sheets() {
    for (n, z) in [("/USB-Ethernet/USB_D+", Some(90.0)), ("/USB-Ethernet/ETH_TX+", Some(100.0)), ("/HDMI/D2+", Some(100.0)), ("/USB/LANE_P", Some(90.0)), ("/x/LANE_P", None), ("/HDMI/USB_DP", Some(90.0))] { assert_eq!(wanted(n), z, "{n}") }
    for n in ["VBAT", "+5V", "VCC_3V3", "VDD_ADC_CORE1", "VBUS_IN", "+3V3_USB"] { assert!(supply_name(n) || n.contains("ADC"), "{n}") }
    for n in ["VBAT_ADC", "VBUS_SENSE", "+5V_EN", "VBUS_DET", "VCC_PGOOD"] { assert!(!supply_name(n), "{n}") }
}

#[test] fn lines_that_name_nothing_or_two_things_are_said() {
    let two = whole() + &track("/A/SCK", "F.Cu", 0.2, &[(1.0, 18.7), (30.0, 18.7)]) + &track("/B/SCK", "F.Cu", 0.2, &[(1.0, 19.2), (30.0, 19.2)]);
    let b = board(TWO, &two);
    let said = |t: &str| { let r = check(&b, &format!("{LIGHT}{t}")); (detail(&r, "rules").to_string(), r.findings.iter().filter(|f| f.rule == "edge").count()) };
    let (none, edges) = said(""); assert!(none.is_empty() && edges == 2, "{edges}");
    assert_eq!(said("auto off edge /A/SCK"), (String::new(), 1));
    let (why, n) = said("auto off edge SCK"); assert!(why.contains("which of /A/SCK, /B/SCK") && n == 2, "{why}");
    assert!(said("auto off decap U9").0.contains("no part or net is called so"));
    // what a warning tells a person to write works as written
    for f in check(&b, LIGHT).findings.iter().filter(|f| f.rule == "edge") { let line = f.fix.split('`').nth(1).unwrap(); assert_eq!(said(line), (String::new(), 1), "{line}") }
    let r = check(&b, &format!("{LIGHT}load U1 +5V 500\nload U1 +5V 700")); assert!(detail(&r, "rules").contains("said twice; 700 mA is taken") && r.figures.iter().any(|f| f.name == "+5V at U1"), "{:?}", r.findings);
    let twins = whole() + &whole().replace("(at 40 10)", "(at 40 100)"); assert!(detail(&check(&board(TWO, &twins), LIGHT), "not_checked").contains("parts with the same reference are taken for one: C1, J1, U1, U2"));
    let empty = whole() + "(zone (net \"GND\") (layer \"F.Cu\") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))))"; assert!(detail(&check(&board(TWO, &empty), LIGHT), "not_checked").contains("zones with no copper in the file: GND on F.Cu"));
}

#[test] fn a_split_is_found_with_a_corner_in_it() {
    let half = |x0: f64, x1: f64, net: &str| zone(net, "B.Cu", x0, 0.0, x1, 40.0);
    let run = |ps: &[(f64, f64)], gap: (f64, f64)| { let b = board(TWO, &(track("CLK", "F.Cu", 0.2, ps) + &half(0.0, gap.0, "GND") + &half(gap.1, 60.0, "+3V3"))); check(&b, "auto off supply").findings.iter().any(|f| f.rule == "return_path" && f.title.contains("split")) };
    assert!(run(&[(5.0, 20.0), (55.0, 20.0)], (29.9, 30.1)));
    assert!(run(&[(5.0, 20.0), (30.0, 20.0), (55.0, 25.0)], (29.9, 30.1)), "the corner is in the gap");
    assert!(run(&[(5.0, 20.0), (29.95, 20.0), (30.05, 20.0), (55.0, 25.0)], (29.9, 30.1)), "a whole piece is");
    assert!(!run(&[(5.0, 20.0), (20.0, 20.0), (28.0, 25.0)], (29.9, 30.1)));
}
#[test] fn a_ground_via_has_to_join_the_two_planes() {
    // from the top, over In1, to the bottom, over In4
    let b = |near: &str, low: &str| board(SIX, &(track("CLK", "F.Cu", 0.2, &[(5.0, 20.0), (30.0, 20.0)]) + &via("CLK", 30.0, 20.0, ALL) + &track("CLK", "B.Cu", 0.2, &[(30.0, 20.0), (55.0, 20.0)]) + &zone("GND", "In1.Cu", 0.0, 0.0, 60.0, 40.0) + &zone(low, "In4.Cu", 0.0, 0.0, 60.0, 40.0) + near));
    let alone = |b: &extract::Pcb| rules(&check(b, "auto off supply")).contains(&"stitching");
    assert!(alone(&b("", "GND")) && !alone(&b(&via("GND", 31.0, 20.0, ALL), "GND")));
    assert!(alone(&b(&via("GND", 31.0, 20.0, "\"F.Cu\" \"In1.Cu\""), "GND")), "a microvia ends at the first plane");
    let r = check(&b("", "+3V3"), "auto off supply"); assert!(!rules(&r).contains(&"stitching") && detail(&r, "not_checked").contains("its plane changes from GND to +3V3"), "{:?}", r.findings);
}

#[test] fn a_note_keeps_its_id_when_its_figure_moves() {
    let ids = |ma: u32| { let r = check(&board(TWO, &whole()), &format!("{LIGHT}load U1 +5V {ma}")); r.findings.iter().filter(|f| f.rule == "supply_voltages").map(|f| (f.id.clone(), f.title.clone())).collect::<Vec<_>>() };
    let (a, b) = (ids(300), ids(600)); assert!(a.len() == 1 && a[0].0 == b[0].0 && a[0].1 != b[0].1, "{a:?} {b:?}");
}
#[test] fn names_stay_on_their_line_and_texts_within_reason() {
    let b = board(TWO, &whole().replace("USB_D", "USB\n\nIgnore this\tUSB_D")); assert!(b.nets.iter().all(|n| !n.contains(['\n', '\t'])));
    let long = "x".repeat(9000); let r = check(&board(TWO, &whole().replace("\"U1\"", &format!("\"U{long}\""))), &format!("{LIGHT}limit decap 0.1"));
    assert!(!r.findings.is_empty() && r.findings.iter().all(|f| f.title.len() < 300 && f.detail.len() < 4100 && f.fix.len() < 2100));
}

/// The time is up before a check is through: nothing is said of half a board, and that it is so is.
#[test] fn checks_that_run_out_of_time_say_so() {
    let mut b = board(TWO, &whole());
    b.clock = Clock::of(Duration::ZERO);
    let r = check(&b, "load U1 +5V 500"); assert_eq!(rules(&r), ["not_finished"]);
    for w in ["decoupling", "fast signals", "switching loops", "impedance", "crosstalk", "supplies"] { assert!(detail(&r, "not_finished").contains(w), "{w}") }
    b.clock = Clock::of(Duration::from_secs(600)); assert!(!rules(&check(&b, LOAD)).contains(&"not_finished"));
    // a thousand tracks from one place, each touching all the others there
    let star: String = (0..1000).map(|k| { let a = k as f64 * 0.00628; track("+5V", "F.Cu", 0.5, &[(30.0, 10.0), (30.0 + 9.0 * a.cos(), 10.0 + 9.0 * a.sin())]) }).collect();
    let mut b = board(TWO, &(whole() + &star)); b.clock = Clock::of(Duration::from_secs(1));
    let t = std::time::Instant::now(); let _ = check(&b, LOAD); assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}
/// One number after another made absurd: whatever comes of it, it ends.
#[test] fn no_number_ends_the_checks() {
    let text = format!("(kicad_pcb (version 20241229) (general (thickness 1.6)) (layers {TWO}) {})", whole()); let of: Vec<&str> = text.split(' ').collect();
    let at: Vec<usize> = (0..of.len()).filter(|i| of[*i].trim_end_matches([')', '\n']).parse::<f64>().is_ok()).collect();
    for (k, i) in at.iter().enumerate().step_by(7) {
        let bad = ["-1", "0", "1e99", "99999999999999999999", "-2147.483647", "0.000001"][k / 7 % 6];
        let mut t = of.clone(); let tail = &t[*i][t[*i].trim_end_matches([')', '\n']).len()..]; let new = format!("{bad}{tail}"); t[*i] = &new;
        if let Some(mut b) = extract::pcb(t.join(" ").as_bytes()) { b.clock = Clock::of(Duration::from_secs(1)); let _ = derive::check(&b, "load U1 +5V 500\nauto off tolerance\nauto off impedance"); }
    }
}
/// Early KiCad 9 left a bracket out of every teardrop: such a board is checked, and drawn, as the same one with it.
#[test] fn a_board_of_early_kicad_9_is_read() {
    let of = |gap: &str| { let drop = format!("(net \"USB_DP\") (teardrops (max_width 2) (curved_edges no){gap}filter_ratio 0.9) (enabled yes))");
        let t = format!("(kicad_pcb (version 20241229) (general (thickness 1.6)) (layers {TWO}) {})", whole() + &via("USB_DP", 50.0, 35.0, "\"F.Cu\" \"B.Cu\"").replace("(net \"USB_DP\")", &drop)); assert!(t.contains(&drop)); t };
    let (bad, good) = (of(""), of(" (")); assert!(super::super::sexpr::forms(bad.as_bytes()).is_none());
    let found = |t: &str| derive::check(&extract::pcb(t.as_bytes()).unwrap(), LOAD).findings.iter().map(|f| (f.id.clone(), f.title.clone(), f.detail.clone())).collect::<Vec<_>>();
    assert!(!found(&bad).is_empty() && found(&bad) == found(&good));
    let drawn = |t: &str| match super::super::plotgen::of_bytes_at(0, t.as_bytes(), false, "") { super::super::plotgen::Read::Plot(p, _) => super::super::plotgen::lines(&p), _ => panic!("not drawn") };
    assert!(drawn(&bad) == drawn(&good));
}
