//! The capacitance between tracks against the exact solution, and the crosstalk check on small boards.
use super::derive::{check, Report};
use super::derive_tests::{board, track, zone, FOUR, TWO};
use super::extract;
use super::impedance::{capacitance, Cut, Stack};
use super::impedance_tests::ratio;
use std::f64::consts::PI;

/// Two thin tracks midway between planes: the even and the odd mode are exact (Cohn 1955), and the capacitance to the other track is
/// half their difference, the whole one half their sum. (The small one takes the error
/// of both: a foil's sharp edges are the hardest for a grid.)
#[test] fn the_capacitance_between_tracks_is_the_exact_one() {
    let (b, foil, er) = (0.5, 1e-4, 4.0f64);
    let s = Stack { copper: vec![(0.0, 0.01), (0.01 + b / 2.0, 0.01 + b / 2.0 + foil), (0.01 + b + foil, 0.02 + b)], er: vec![er, er], mask: [(0.0, 1.0); 2] };
    for (w, g) in [(0.2, 0.1), (0.2, 0.2), (0.4, 0.3)] {
        let sheet = vec![(-1e3, 1e3)];
        let (own, far) = ((PI * w / 2.0 / b).tanh(), (PI * (w + g) / 2.0 / b).tanh());
        // pF per mm of a line of that mode
        let c = |k: f64| er.sqrt() / 299_792_458.0 / (30.0 * PI / er.sqrt() * ratio(k)) * 1e9;
        let (even, odd) = (c(own * far), c(own / far));
        let other = vec![vec![], vec![(w + g, 2.0 * w + g)], vec![]];
        let (all, to) = capacitance(&s, &Cut { layer: 1, line: (0.0, w), mate: None, still: vec![sheet.clone(), other[1].clone(), sheet], reach: 3.0 }, &[other]).unwrap();
        assert!((all / ((odd + even) / 2.0) - 1.0).abs() < 0.03, "{w} {g}: {all} {}", (odd + even) / 2.0);
        assert!((to[0] / ((odd - even) / 2.0) - 1.0).abs() < 0.07, "{w} {g}: {} {}", to[0], (odd - even) / 2.0);
    }
}

/// A part whose pads have pin names: (number, x, y, net, pin type, pin name).
fn named(r: &str, x: f64, y: f64, pads: &[(&str, f64, f64, &str, &str, &str)]) -> String {
    let ps: String = pads.iter().map(|(n, px, py, net, ty, what)| format!("(pad \"{n}\" smd rect (at {px} {py}) (size 0.4 0.4) (layers \"F.Cu\") (net \"{net}\") (pinfunction \"{what}\") (pintype \"{ty}\"))")).collect();
    format!("(footprint \"x\" (layer \"F.Cu\") (at {x} {y}) (property \"Reference\" \"{r}\" (at 0 0)) {ps})\n")
}
/// A converter from 12 V: its switch net and its feedback both run right from U1 for 10 mm, `gap` mm between them, over a plane 1.6 mm
/// down.
fn buck(gap: f64, more: &str) -> extract::Pcb {
    let y = 0.35 + gap;
    board(TWO, &(named("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "Net-(U1-SW)", "output", "SW"), ("2", 0.0, y, "Net-(U1-FB)", "input", "FB"), ("3", -2.0, 0.0, "+12V", "power_in", "VIN"), ("4", -2.0, 2.0, "GND", "power_in", "GND")])
        + &named("L1", 10.0, -1.0, &[("1", 0.0, 1.0, "Net-(U1-SW)", "passive", ""), ("2", 4.0, 0.0, "+3V3", "passive", "")]) + &named("R1", 10.0, y, &[("1", 0.0, 0.0, "Net-(U1-FB)", "passive", ""), ("2", 1.0, 0.0, "+3V3", "passive", "")]) + &named("R2", 10.0, y + 1.0, &[("1", 0.0, 0.0, "Net-(U1-FB)", "passive", ""), ("2", 1.0, 0.0, "GND", "passive", "")])
        + &track("Net-(U1-SW)", "F.Cu", 0.5, &[(0.0, 0.0), (10.0, 0.0)]) + &track("Net-(U1-FB)", "F.Cu", 0.2, &[(0.0, y), (10.0, y)]) + &zone("GND", "B.Cu", -20.0, -20.0, 40.0, 40.0) + more))
}
const ONLY: &str = "auto off supply\nauto off decap\n";
fn said(b: &extract::Pcb, text: &str) -> Report { check(b, &format!("{ONLY}{text}")) }
fn hit(r: &Report) -> Option<&super::super::findings::Finding> { r.findings.iter().find(|f| f.rule == "crosstalk") }
fn level(r: &Report) -> f64 { let d = &r.findings.iter().find(|f| f.rule == "crosstalk-result").map(|f| f.detail.clone()).unwrap_or_default(); d.split("Net-(U1-FB) ").nth(1).map_or(0.0, |d| { let (n, u) = d.split_once(' ').unwrap(); n.parse::<f64>().unwrap() * if u.starts_with("mV") { 1.0 } else { 1e3 } }) }

#[test] fn a_switching_node_beside_a_feedback_track_is_found() {
    let r = said(&buck(0.2, ""), ""); let x = hit(&r).expect("a finding");
    assert_eq!(x.title, "Net-(U1-FB): disturbed by Net-(U1-SW)"); assert_eq!(r.checked.quiet, 1);
    assert!(x.detail.contains("(a switching node, swinging 12 V)") && x.detail.contains("0.20 mm apart on F.Cu") && x.detail.contains("close for 9.") && x.fix.contains("its resistors next to the pin"), "{x:?}");
    // farther away it is less, and in the end nothing to speak of
    let far: Vec<f64> = [0.2, 0.6, 1.5, 6.0].iter().map(|g| level(&said(&buck(*g, ""), ""))).collect();
    assert!(far.windows(2).all(|w| w[0] > 1.3 * w[1]) && far[3] < 20.0, "{far:?}"); assert!(hit(&said(&buck(6.0, ""), "")).is_none());
    // ground between the two takes most of it
    let open = level(&said(&buck(0.9, ""), "")); let shut = level(&said(&buck(0.9, &track("GND", "F.Cu", 0.5, &[(-1.0, 0.7), (11.0, 0.7)])), "")); assert!(shut < 0.4 * open, "{open} {shut}");
    // a capacitor to ground holds the net: nothing to look at
    let r = said(&buck(0.2, &named("C1", 5.0, 0.55, &[("1", 0.0, 0.0, "Net-(U1-FB)", "passive", ""), ("2", 0.0, 1.0, "GND", "passive", "")])), ""); assert!(hit(&r).is_none() && r.checked.quiet == 0);
}
#[test] fn a_clock_under_an_analog_track_is_found_by_layer() {
    let b = |plane: &str| board(FOUR, &(r#"(setup (stackup (layer "F.Cu" (type "copper") (thickness 0.035)) (layer "d1" (type "prepreg") (thickness 0.2)) (layer "In1.Cu" (type "copper") (thickness 0.035)) (layer "d2" (type "core") (thickness 1.0)) (layer "In2.Cu" (type "copper") (thickness 0.035)) (layer "d3" (type "prepreg") (thickness 0.2)) (layer "B.Cu" (type "copper") (thickness 0.035))))"#.to_string()
        + &named("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "/ANALOG.A0", "bidirectional", "PA0/AIN0")]) + &named("J1", 30.0, 0.0, &[("1", 0.0, 0.0, "/ANALOG.A0", "passive", "")]) + &track("/ANALOG.A0", "F.Cu", 0.2, &[(0.0, 0.0), (30.0, 0.0)])
        + &named("U2", 0.0, 5.0, &[("1", 0.0, 0.0, "/SPI_SCK", "output", "SCK")]) + &named("J2", 30.0, 5.0, &[("1", 0.0, 0.0, "/SPI_SCK", "passive", "")]) + &track("/SPI_SCK", "In1.Cu", 0.2, &[(0.0, 0.0), (30.0, 0.0)]) + plane));
    let r = said(&b(""), ""); let x = hit(&r).unwrap(); assert!(x.title == "ANALOG.A0: disturbed by SPI_SCK" && x.detail.contains("a clock, swinging 3.300 V") && x.detail.contains("on F.Cu with the other on In1.Cu"), "{x:?}");
}
#[test] fn a_person_can_say_what_is_noisy_and_what_is_quiet() {
    let b = board(TWO, &(named("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "A", "bidirectional", ""), ("2", 0.0, 0.4, "B", "bidirectional", "")]) + &named("J1", 20.0, 0.0, &[("1", 0.0, 0.0, "A", "passive", ""), ("2", 0.0, 0.4, "B", "passive", "")])
        + &track("A", "F.Cu", 0.2, &[(0.0, 0.0), (20.0, 0.0)]) + &track("B", "F.Cu", 0.2, &[(0.0, 0.4), (20.0, 0.4)])));
    assert!(said(&b, "").idle(), "two plain signals are nobody's business");
    let r = said(&b, "noisy A 10\nquiet B"); let x = hit(&r).unwrap(); assert!(x.detail.starts_with("A (noisy, swinging 10 V) moves B (marked quiet)"), "{x:?}");
    // it goes by the voltage
    let of = |t: &str| hit(&said(&b, &format!("limit crosstalk 1\n{t}"))).unwrap().detail.split("by about ").nth(1).unwrap().split_once(' ').map(|(n, u)| n.parse::<f64>().unwrap() * if u.starts_with("mV") { 1.0 } else { 1e3 }).unwrap();
    let (one, five) = (of("noisy A 0.1\nquiet B"), of("noisy A 0.3\nquiet B")); assert!((five / one - 3.0).abs() < 0.1, "{one} {five}");
    assert!(hit(&said(&b, "noisy A\nquiet B")).unwrap().fix.contains("Say the true swing with `noisy A VOLTS`"));
    for off in ["auto off crosstalk B", "auto off crosstalk A", "auto off crosstalk", "limit crosstalk 9000"] { assert!(hit(&said(&b, &format!("noisy A 10\nquiet B\n{off}"))).is_none(), "{off}") }
    let r = said(&b, "noisy X 3\nquiet Y\nnoisy A lots"); let d = &r.findings.iter().find(|f| f.rule == "rules").unwrap().detail;
    assert!(d.contains("noisy X: no such net") && d.contains("quiet Y: no such net") && d.contains("line 5: noisy: lots is not a voltage"), "{d}");
}
/// What is taken for noisy and sensitive, by pins and names, and what is not.
#[test] fn noisy_and_sensitive_nets_are_known_by_their_parts() {
    // one net on U1's pin and on the other part, 20 mm beside a net told to be the other kind
    let looked = |net: &str, pin: &str, ty: &str, other: &str| {
        let b = board(TWO, &(named("U1", 0.0, 0.0, &[("1", 0.0, 0.0, net, ty, pin)]) + &named(other, 20.0, 0.0, &[("1", 0.0, 0.0, net, "passive", ""), ("2", 1.0, 0.0, "+5V", "passive", "")]) + &track(net, "F.Cu", 0.2, &[(0.0, 0.0), (20.0, 0.0)])
            + &named("U2", 0.0, 0.4, &[("1", 0.0, 0.0, "T", "bidirectional", "")]) + &named("J1", 20.0, 0.4, &[("1", 0.0, 0.0, "T", "passive", "")]) + &track("T", "F.Cu", 0.2, &[(0.0, 0.4), (20.0, 0.4)])));
        (hit(&said(&b, "quiet T")).is_some(), hit(&said(&b, "noisy T 10")).is_some())
    };
    for (net, pin, ty, other) in [("Net-(U1-SW)", "SW", "output", "L1"), ("Net-(D1-K)", "SW", "power_out", "L1"), ("/SPI.SCK", "PA5/AIN1", "bidirectional", "R1"), ("CLK10", "", "output", "R1"), ("Net-(U1-MCLK)", "MCLK", "output", "R1"), ("LED_PWM2", "", "output", "R1")] { assert_eq!(looked(net, pin, ty, other), (true, false), "{net}") }
    for (net, pin, ty, other) in [("Net-(U1-FB)", "FB", "input", "R1"), ("Net-(U1-FB+)", "FB+_2", "input", "R1"), ("Net-(U1-RT{slash}CLK)", "RT/CLK", "passive", "R1"), ("Net-(U1-PH0)", "PH0", "input", "Y1"), ("/ANALOG.A0", "P1.04/AIN0", "bidirectional", "R1"), ("/BAT_ADC", "PA0", "bidirectional", "R1")] { assert_eq!(looked(net, pin, ty, other), (false, true), "{net}") }
    for (net, pin, ty, other) in [("Net-(U1-Y)", "Y+SIN", "output", "L1"), ("/SWCLK", "SWCLK", "input", "R1"), ("/SDA", "P1.11/AIN4", "bidirectional", "R1"), ("Net-(U1-PA5)", "PA5/CLK", "bidirectional", "R1"), ("/VREF", "OUT", "output", "R1"), ("CLKMOD", "", "input", "R1")] { assert_eq!(looked(net, pin, ty, other), (false, false), "{net}") }
}
