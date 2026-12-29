//! What makes a board radiate, on small boards: tracks at the edge, clocks over gaps, converters' loops.
use super::derive::{check, letters, Report};
use super::derive_tests::{board, part, track, zone, FOUR, TWO};
use super::emc::rim;
use super::extract;
use super::super::findings::Finding;

const ONLY: &str = "auto off supply\nauto off decap\nauto off crosstalk\nauto off impedance\n";
fn said(b: &extract::Pcb, text: &str) -> Report { check(b, &format!("{ONLY}{text}")) }
fn of<'a>(r: &'a Report, rule: &str) -> Vec<&'a Finding> { r.findings.iter().filter(|f| f.rule == rule).collect() }
fn edge(what: &str) -> String { format!("({what} (layer \"Edge.Cuts\"))\n") }
fn outline() -> String { edge("gr_rect (start 0 0) (end 100 50)") }
fn via(net: &str, x: f64, y: f64) -> String { format!("(via (at {x} {y}) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"{net}\"))\n") }
/// A net from (10, y) for `long` mm along the upper edge of a board whose plane stops 0.3 mm short of it.
fn along(net: &str, y: f64, long: f64, more: &str) -> extract::Pcb {
    board(TWO, &(outline() + &part("U1", 10.0, y, &[("1", 0.0, 0.0, net, "output")]) + &part("U2", 10.0 + long, y, &[("1", 0.0, 0.0, net, "input")]) + &track(net, "F.Cu", 0.2, &[(10.0, y), (10.0 + long, y)]) + &zone("GND", "B.Cu", 0.3, 0.3, 99.7, 49.7) + more))
}

#[test] fn a_clock_along_the_edge_is_found() {
    let b = along("/SPI_CLK", 1.0, 30.0, ""); let r = said(&b, ""); let x = of(&r, "edge");
    assert!(x.len() == 1 && r.checked.fast == 1, "{:?}", r.findings);
    // 1.0 less the plane's 0.3 and half the track; the plane is 1.6 less a copper deep
    assert!(x[0].title == "SPI_CLK: runs along the board's edge" && x[0].detail.contains("runs 30.0 mm") && x[0].detail.contains("(1.56 mm)") && x[0].detail.contains("with 0.60 mm of plane"), "{x:?}");
    assert!(x[0].fix.contains("Move the track in, by 1.0 mm") && x[0].anchors[0].net == "/SPI_CLK" && x[0].anchors[0].y == 1.0, "{x:?}");
    // farther in than the plane is deep, too short to matter, slow, or told to be quiet
    for (net, y, long) in [("/SPI_CLK", 2.0, 30.0), ("/SPI_CLK", 1.0, 9.0), ("/LED", 1.0, 30.0), ("/LED_PWM", 1.0, 30.0), ("/SWCLK", 1.0, 30.0)] { assert!(of(&said(&along(net, y, long, ""), ""), "edge").is_empty(), "{net} {y} {long}") }
    for (net, y, long, text) in [("/LED", 1.0, 30.0, "noisy LED"), ("/SPI_CLK", 1.0, 9.0, "limit edge 5")] { assert_eq!(of(&said(&along(net, y, long, ""), text), "edge").len(), 1, "{text}") }
    for text in ["auto off edge SPI_CLK", "auto off edge", "quiet SPI_CLK", "limit edge 40"] { assert!(of(&said(&b, text), "edge").is_empty(), "{text}") }
    // straight out to the edge is no run along it
    let out = board(TWO, &(outline() + &part("U1", 50.0, 25.0, &[("1", 0.0, 0.0, "CLK", "output")]) + &part("J1", 50.0, 0.8, &[("1", 0.0, 0.0, "CLK", "passive")]) + &track("CLK", "F.Cu", 0.2, &[(50.0, 25.0), (50.0, 0.8)]) + &zone("GND", "B.Cu", 0.3, 0.3, 99.7, 49.7)));
    let r = said(&out, ""); assert!(of(&r, "edge").is_empty() && r.checked.fast == 1);
    // a pair is one signal; a plane that ends far from the edge is `return`'s
    let two = along("USB_D+", 1.0, 30.0, &track("USB_D-", "F.Cu", 0.2, &[(10.0, 0.6), (40.0, 0.6)])); let r = said(&two, "auto off skew"); let x = of(&r, "edge");
    assert!(x.len() == 1 && x[0].title == "USB_D+/-: runs along the board's edge" && x[0].detail.starts_with("USB_D- runs") || x[0].detail.starts_with("USB_D+ runs"), "{x:?}");
}
#[test] fn ground_tied_down_beside_the_track_shields_it() {
    let guard = track("GND", "F.Cu", 0.2, &[(9.0, 0.5), (41.0, 0.5)]).replace("segment", "ignored") + &zone("GND", "F.Cu", 5.0, 0.3, 45.0, 0.7);
    assert_eq!(of(&said(&along("CLK", 1.2, 30.0, &guard), ""), "edge").len(), 1, "without a via it only hangs there");
    let ties: String = (0..8).map(|k| via("GND", 9.0 + 5.0 * k as f64, 0.5)).collect();
    assert!(of(&said(&along("CLK", 1.2, 30.0, &(guard + &ties)), ""), "edge").is_empty());
}
#[test] fn the_outline_is_read_whatever_it_is_drawn_with() {
    let len = |b: &extract::Pcb| rim(b).iter().map(|(p, q)| (((p.x - q.x).pow(2) + (p.y - q.y).pow(2)) as f64).sqrt() / 1e6).sum::<f64>();
    let is = |body: String, want: f64| { let l = len(&board(TWO, &body)); assert!((l - want).abs() < 0.005 * want, "{l} {want}: {body}") };
    is(outline(), 300.0);
    let round = std::f64::consts::PI * 40.0;
    is(edge("gr_circle (center 30 30) (end 50 30)"), round);
    is(edge("gr_arc (start 10 30) (mid 30 10) (end 50 30)") + &edge("gr_arc (start 50 30) (mid 30 50) (end 10 30)"), round);
    is(edge("gr_arc (start 50 30) (mid 30 10) (end 10 30)") + &edge("gr_line (start 10 30) (end 50 30)"), round / 2.0 + 40.0); // the other way round
    is(edge("gr_poly (pts (xy 0 0) (xy 30 0) (xy 30 40))"), 120.0);
    is(edge("gr_curve (pts (xy 0 0) (xy 10 0) (xy 20 0) (xy 30 0))"), 30.0);
    is(format!("(footprint \"x\" (layer \"F.Cu\") (at 50 50 90) (property \"Reference\" \"J1\" (at 0 0)) (fp_line (start 0 0) (end 25 0) (layer \"Edge.Cuts\")))\n"), 25.0);
    // holes are no edge, a long slot is one; a hole's pieces count as one shape
    let hole = edge("gr_circle (center 30 30) (end 31.6 30)") + &edge("gr_line (start 60 30) (end 65 30)") + &edge("gr_line (start 65 30) (end 65 35)");
    is(outline() + &hole, 300.0); is(outline() + &hole + &edge("gr_rect (start 20 20) (end 40 22)"), 344.0);
    let near = along("CLK", 25.0, 30.0, &edge("gr_circle (center 25 23.5) (end 25 24.7)")); assert!(of(&said(&near, "limit edge 1"), "edge").is_empty());
}
#[test] fn a_board_of_unknown_depth_is_not_judged() {
    let b = board(FOUR, &(outline() + &part("U1", 10.0, 0.5, &[("1", 0.0, 0.0, "CLK", "output")]) + &part("U2", 40.0, 0.5, &[("1", 0.0, 0.0, "CLK", "input")]) + &track("CLK", "F.Cu", 0.2, &[(10.0, 0.5), (40.0, 0.5)]) + &zone("GND", "In1.Cu", 0.3, 0.3, 99.7, 49.7)));
    let r = said(&b, ""); assert!(of(&r, "edge").is_empty() && of(&r, "not_checked").iter().any(|f| f.detail.contains("edge: the board file has no stackup")), "{:?}", r.findings);
}

#[test] fn a_clock_needs_a_plane_that_runs_on_too() {
    let b = |net: &str| board(TWO, &(part("U1", 10.0, 20.0, &[("1", 0.0, 0.0, net, "output")]) + &part("U2", 50.0, 20.0, &[("1", 0.0, 0.0, net, "input")]) + &track(net, "F.Cu", 0.2, &[(10.0, 20.0), (50.0, 20.0)]) + &zone("GND", "B.Cu", 0.0, 0.0, 25.0, 40.0) + &zone("GND", "B.Cu", 35.0, 0.0, 60.0, 40.0)));
    let r = said(&b("/MCLK"), ""); let x = of(&r, "return_path");
    assert!(x.len() == 1 && x[0].title == "MCLK: no plane under part of the track" && x[0].detail.contains("runs 10.0 mm"), "{:?}", r.findings);
    assert!(of(&said(&b("/LED"), ""), "return_path").is_empty() && of(&said(&b("/MCLK"), "auto off return MCLK"), "return_path").is_empty());
    assert_eq!(of(&said(&b("/LED"), "noisy LED 5"), "return_path").len(), 1);
    // and a ground via where it changes plane
    let down = |more: &str| board(FOUR, &(part("U1", 10.0, 20.0, &[("1", 0.0, 0.0, "MCLK", "output")]) + &part("U2", 50.0, 20.0, &[("1", 0.0, 0.0, "MCLK", "input")]) + &track("MCLK", "F.Cu", 0.2, &[(10.0, 20.0), (30.0, 20.0)]) + &via("MCLK", 30.0, 20.0) + &track("MCLK", "B.Cu", 0.2, &[(30.0, 20.0), (50.0, 20.0)])
        + &zone("GND", "In1.Cu", 0.0, 0.0, 60.0, 40.0) + &zone("GND", "In2.Cu", 0.0, 0.0, 60.0, 40.0) + more));
    let r = said(&down(""), "auto off edge"); let x = of(&r, "stitching");
    assert!(x.len() == 1 && x[0].title == "MCLK: no ground via at its layer change" && x[0].detail.starts_with("A via of the track has no ground via"), "{:?}", r.findings);
    assert!(of(&said(&down(&via("GND", 31.0, 20.0)), "auto off edge"), "stitching").is_empty());
}

/// A part whose pads have pin names, on `layer`: (number, x, y, net, pin type, pin name).
fn named(r: &str, lib: &str, layer: &str, x: f64, y: f64, pads: &[(&str, f64, f64, &str, &str, &str)]) -> String {
    let ps: String = pads.iter().map(|(n, px, py, net, ty, what)| format!("(pad \"{n}\" smd rect (at {px} {py}) (size 0.4 0.4) (layers \"{layer}\") (net \"{net}\") (pinfunction \"{what}\") (pintype \"{ty}\"))")).collect();
    format!("(footprint \"{lib}\" (layer \"{layer}\") (at {x} {y}) (property \"Reference\" \"{r}\" (at 0 0)) {ps})\n")
}
fn cap(r: &str, lib: &str, layer: &str, x: f64, net: &str) -> String { named(r, lib, layer, x, 0.0, &[("1", 0.0, 0.0, net, "passive", ""), ("2", 0.0, 2.0, "GND", "passive", "")]) }
const C: &str = "Capacitor_SMD:C_0805_2012Metric";
/// U1 at (0, 0): the switch at its right, input and ground 2 mm apart at its left; the coil to 3V3; a plane under it all but `hole`.
fn chip(pins: [&str; 2], coil: &str, more: &str, hole: bool) -> extract::Pcb {
    let u = named("U1", "x", "F.Cu", 0.0, 0.0, &[("1", 0.0, 0.0, "+12V", "power_in", pins[0]), ("2", 0.0, 2.0, "GND", "power_in", "GND"), ("3", 2.0, 0.0, "SW", "power_in", "SW_3"), ("4", 2.0, 2.0, "+24V", "power_out", pins[1])]);
    let plane = if hole { zone("GND", "B.Cu", -40.0, -20.0, -7.0, 40.0) + &zone("GND", "B.Cu", 6.0, -20.0, 40.0, 40.0) } else { zone("GND", "B.Cu", -40.0, -20.0, 40.0, 40.0) };
    board(TWO, &(u + &named("L1", "x", "F.Cu", 5.0, 0.0, &[("1", 0.0, 0.0, "SW", "passive", ""), ("2", 4.0, 0.0, coil, "passive", "")]) + &plane + more))
}
fn buck(more: &str, hole: bool) -> extract::Pcb { chip(["VIN_1", "PG"], "+3V3", more, hole) }
fn loops(b: &extract::Pcb, text: &str) -> Vec<Finding> { of(&said(b, text), "switching_loop").into_iter().cloned().collect() }

#[test] fn a_far_input_capacitor_makes_a_long_loop() {
    // pads 0.4 wide: 5.6 mm there and 5.6 back
    let b = buck(&cap("Cin1", C, "F.Cu", -6.0, "+12V"), false); let x = loops(&b, "");
    assert!(x.len() == 1 && x[0].title == "U1: switching loop 11.2 mm long between its parts" && x[0].detail.contains("U1.1 to Cin1.1 5.6 mm, Cin1.2 to U1.2 5.6 mm") && x[0].fix.starts_with("Put a ceramic capacitor right at U1.1 and U1.2, or move Cin1 there"), "{x:?}");
    assert!(x[0].anchors[0].reference == "U1");
    for text in ["auto off loop U1", "auto off loop", "limit loop 12"] { assert!(loops(&b, text).is_empty(), "{text}") }
    // a nearer one is taken, unless it is too slow, or on the other side of a thick board
    let far = cap("C1", C, "F.Cu", -6.0, "+12V");
    assert!(loops(&buck(&(far.clone() + &cap("C2", C, "F.Cu", -2.0, "+12V")), false), "").is_empty());
    assert_eq!(loops(&buck(&(far.clone() + &cap("C2", "Capacitor_THT:CP_Radial_D8.0mm_P3.50mm", "F.Cu", -2.0, "+12V")), false), "").len(), 1);
    let under = loops(&buck(&(far + &cap("C2", C, "B.Cu", -2.0, "+12V")), false), "limit loop 6"); assert!(under.len() == 1 && under[0].detail.contains("U1.1 to C2.1 3.2 mm"), "{under:?}");
    assert_eq!(said(&b, "").checked.loops, 1);
}
#[test] fn the_loop_wants_ground_under_it() {
    let at = |x: f64, hole: bool| loops(&buck(&cap("C1", C, "F.Cu", x, "+12V"), hole), "");
    assert!(at(-5.0, false).is_empty());
    let x = at(-5.0, true); assert!(x.len() == 1 && x[0].title == "U1: no ground under its switching loop" && x[0].fix.starts_with("Keep the ground on the next layer whole under U1, C1"), "{x:?}");
    assert!(at(-1.5, true).is_empty(), "a loop of a millimetre or two is small anyway");
    let x = at(-6.0, true); assert!(x.len() == 1 && x[0].title.contains("11.2 mm") && x[0].detail.contains("There is also no ground copper under part of it"), "{x:?}");
}
#[test] fn the_loop_is_where_the_converter_puts_it() {
    // with a diode to ground: input capacitor, chip, diode
    let diode = |to: &str| named("D1", "Diode_SMD:D_SMA", "F.Cu", 2.0, 6.0, &[("1", 0.0, 0.0, "SW", "passive", "K"), ("2", -4.0, 0.0, to, "passive", "A")]);
    let x = loops(&buck(&(cap("C1", C, "F.Cu", -2.0, "+12V") + &diode("GND")), false), "limit loop 6");
    assert!(x.len() == 1 && x[0].detail.contains("U1.1 to C1.1 1.6 mm, C1.2 to D1.2 3.6 mm, D1.1 to U1.3 5.6 mm") && x[0].fix.starts_with("Put D1 right at U1.3, and a ceramic capacitor (C1 or another) right between U1.1 and D1.2"), "{x:?}");
    // stepping up through a diode: the output's capacitor
    let up = |more: String| chip(["VIN", "PG"], "+12V", &more, false);
    let x = loops(&up(diode("+30V") + &cap("C1", C, "F.Cu", -1.0, "+12V") + &cap("C9", C, "F.Cu", -8.0, "+30V")), "");
    assert!(x.len() == 1 && x[0].detail.contains("U1, D1, C9") && x[0].detail.contains("C9.2 to U1.2 7.6 mm"), "{x:?}");
    // stepping up by itself: its output pin's
    let x = loops(&chip(["VIN", "VOUT"], "+12V", &(cap("C1", C, "F.Cu", -1.0, "+12V") + &cap("C9", C, "F.Cu", 9.0, "+24V")), false), "");
    assert!(x.len() == 1 && x[0].detail.contains("U1.4 to C9.1"), "{x:?}");
    // up and down: the coil between two pins of the chip, a loop at the input and one at the output
    let u = named("U1", "x", "F.Cu", 0.0, 0.0, &[("1", 0.0, 0.0, "+12V", "power_in", "VIN"), ("2", 0.0, 2.0, "GND", "power_in", "PGND"), ("3", 2.0, 0.0, "A", "bidirectional", "L1"), ("4", 2.0, 2.0, "B", "bidirectional", "L2"), ("5", 2.0, 4.0, "+5V", "power_out", "VOUT")]);
    let both = |ci: f64, co: f64| board(TWO, &(u.clone() + &named("L1", "x", "F.Cu", 5.0, 0.0, &[("1", 0.0, 0.0, "A", "passive", ""), ("2", 0.0, 2.0, "B", "passive", "")]) + &zone("GND", "B.Cu", -40.0, -20.0, 40.0, 40.0) + &cap("C1", C, "F.Cu", ci, "+12V") + &cap("C2", C, "F.Cu", co, "+5V")));
    assert_eq!(said(&both(-1.0, 1.0), "").checked.loops, 2); assert!(loops(&both(-1.0, 1.0), "").is_empty());
    for (ci, co, cap) in [(-8.0, 1.0, "C1"), (-1.0, 14.0, "C2")] { let x = loops(&both(ci, co), ""); assert!(x.len() == 1 && x[0].detail.contains(&format!("loop of U1, {cap}:")), "{cap}: {x:?}") }
    // what cannot be told is said
    let r = said(&buck(&named("Q1", "x", "F.Cu", 3.0, 3.0, &[("1", 0.0, 0.0, "SW", "passive", "D")]), false), ""); assert!(of(&r, "switching_loop").is_empty() && of(&r, "not_checked")[0].detail.contains("U1's switching loop: its transistors are parts of their own"));
}
#[test] fn a_part_named_for_its_job_is_what_it_is() {
    for (r, l) in [("C12", "C"), ("Cin1", "C"), ("Cboot", "C"), ("Rfbt2", "R"), ("Lout1", "L"), ("CN3", "CN"), ("Conn1", "Conn"), ("Relay2", "Relay"), ("Crystal1", "Crystal"), ("FB1", "FB"), ("J1", "J"), ("", ""), ("Ω1", "Ω")] { assert_eq!(letters(r), l, "{r}") }
}
