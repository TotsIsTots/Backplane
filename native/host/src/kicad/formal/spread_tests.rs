//! The boards a fab makes, held against what is known of how an impedance and a resistance move.
use super::derive::{check, check_for, Report};
use super::derive_tests::{board, part, track, zone, FOUR, TWO};
use super::extract::Pcb;
use super::impedance::{ohms, Cut, Stack};
use super::made::Fab;
use super::spread::{narrower, range, thinnest, Left, Tol};
use super::super::findings::Finding;

fn jlc() -> Fab { Fab::of(crate::fab::store::baseline("jlcpcb").unwrap(), true, None) }
fn found<'a>(r: &'a Report, rule: &str) -> Option<&'a Finding> { r.findings.iter().find(|f| f.rule == rule) }
/// Hammerstad's formula for one track over a plane, in ohms.
fn formula(w: f64, h: f64, t: f64, er: f64) -> f64 {
    let w = w + t / std::f64::consts::PI * (1.0 + (2.0 * h / t).ln());
    let u = w / h;
    let ee = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 / (1.0 + 12.0 / u).sqrt();
    if u <= 1.0 { 60.0 / ee.sqrt() * (8.0 / u + u / 4.0).ln() } else { 376.73 / ee.sqrt() / (u + 1.393 + 0.667 * (u + 1.444).ln()) }
}
#[test] fn an_impedance_moves_as_the_formula_says() {
    // 0.35 mm over 0.2 mm of FR-4: near 50 ohms
    let (w, h, t, er) = (0.35, 0.2, 0.035, 4.4);
    let s = Stack { copper: vec![(0.0, t), (t + h, 2.0 * t + h)], er: vec![er], mask: [(0.0, 1.0); 2] };
    let c = Cut { layer: 0, line: (0.0, w), mate: None, still: vec![vec![], vec![(-1e3, 1e3)]], reach: 3.0 };
    let r = range(&s, &c, &Tol::default()).unwrap();
    let z = |w: f64, h: f64, t: f64, er: f64| formula(w, h, t, er) / formula(0.35, 0.2, 0.035, 4.4);
    let (least, most) = (z(0.42, 0.18, 0.0366, 4.62), z(0.28, 0.22, 0.0334, 4.18));
    assert!((r.worst.0 / least - 1.0).abs() < 0.015 && (r.worst.1 / most - 1.0).abs() < 0.015, "{r:?} {least} {most}");
    // each by itself, their squares added
    let up = [z(0.28, h, t, er), z(w, 0.22, t, er), z(w, h, 0.0334, er), z(w, h, t, 4.18)].iter().map(|x| x.ln().powi(2)).sum::<f64>().sqrt().exp();
    assert!((r.likely.1 / up - 1.0).abs() < 0.015 && r.most == "track width", "{r:?} {up}");
    assert!(r.worst.0 < r.likely.0 && r.likely.0 < 1.0 && 1.0 < r.likely.1 && r.likely.1 < r.worst.1);
    // nothing varies, nothing moves; a tight gap is not etched shut
    let none = range(&s, &c, &Tol { track: Some(0.0), laminate: 0.0, er: 0.0, control: None }).unwrap(); assert!(none.likely.1 < 1.005 && none.likely.0 > 0.995);
    let pair = Cut { mate: Some((w + 0.05, 2.0 * w + 0.05)), ..c.clone() }; assert!(ohms(&s, &pair).is_some() && range(&s, &pair, &Tol::default()).unwrap().likely.0 > 0.5);
}
#[test] fn copper_is_as_thin_as_the_standard_lets_it() {
    let um = |t: f64, inner| (thinnest(t / 1e3, inner) * 1e4).round() / 10.0;
    assert_eq!([um(35.0, false), um(43.2, false), um(70.0, false), um(15.2, true), um(17.5, true), um(35.0, true), um(70.0, true)], [33.4, 33.4, 47.9, 11.4, 11.4, 24.9, 55.7]);
    // heavier or lighter than the table: in proportion
    assert_eq!([um(140.0, false), um(10.0, true)], [91.0, 6.5]);
    assert_eq!([narrower(0.2, 0.035, 0.2), narrower(3.0, 0.035, 0.2), narrower(3.0, 0.105, 0.2)].map(|v| (v * 1e3).round()), [40.0, 100.0, 210.0]);
}
fn usb(w: f64, more: &str) -> Pcb {
    let s = "(setup (stackup (layer \"F.Cu\" (type \"copper\") (thickness 0.035)) (layer \"dielectric 1\" (type \"prepreg\") (thickness 0.2104) (epsilon_r 4.4)) (layer \"In1.Cu\" (type \"copper\") (thickness 0.0152)) (layer \"dielectric 2\" (type \"core\") (thickness 1.065) (epsilon_r 4.6)) (layer \"In2.Cu\" (type \"copper\") (thickness 0.0152)) (layer \"dielectric 3\" (type \"prepreg\") (thickness 0.2104) (epsilon_r 4.4)) (layer \"B.Cu\" (type \"copper\") (thickness 0.035))))";
    board(FOUR, &(s.to_string() + &track("USB_D+", "F.Cu", w, &[(0.0, 0.0), (30.0, 0.0)]) + &track("USB_D-", "F.Cu", w, &[(0.0, w + 0.2), (30.0, w + 0.2)]) + &zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0) + more))
}
#[test] fn an_impedance_right_as_drawn_may_be_made_wrong() {
    // in the middle: what may come of it is told, and what to order, as no other width would do better
    let mid = 0.30;
    let r = check_for(&usb(mid, ""), "", Some(&jlc())); assert!(r.findings.iter().all(|x| x.severity == "info"), "{:?}", r.findings);
    let (lo, hi) = r.figures[0].spread.unwrap(); assert!((70.0..81.0).contains(&lo) && (99.0..112.0).contains(&hi), "{lo} {hi}");
    let x = found(&r, "impedance_figures").unwrap();
    assert!(x.detail.contains(&format!("as made {lo:.0} to {hi:.0}, at worst ")) && x.detail.contains("; 81 to 99 with impedance control.") && x.detail.contains("As made: tracks ±20 %, laminate ±10 %"), "{}", x.detail);
    assert_eq!(x.fix, "Order the board with impedance control and give 90 Ω for USB_D+/-: jlcpcb then holds it to ±10 %");
    // within 15 % of 90, near its end
    let b = usb(0.40, "");
    let r = check_for(&b, "", Some(&jlc())); let x = found(&r, "impedance_range").unwrap_or_else(|| panic!("{:?}", r.findings));
    assert!(found(&r, "impedance").is_none() && x.severity == "warning" && x.title.starts_with("USB_D+/-: 79 Ω by the drawing, but may be made 71 Ω"), "{x:?}");
    assert!(x.detail.contains("jlcpcb holds an impedance to ±10 % when the order asks for it: that makes 71 to 87 Ω, and the limit is 76 to 103 Ω") && x.fix.starts_with(&format!("Tracks {mid:.2} mm wide instead of ")), "{x:?}");
    // a fab that says nothing of impedances: by the tolerances alone, and only what another width cures is a warning
    let r = check(&b, "tolerance track 10\ntolerance laminate 5"); let x = found(&r, "impedance_range").unwrap_or_else(|| panic!("{:?}", r.findings)); assert!(x.detail.contains("With tracks ±10 %, laminate ±5 %") && x.detail.contains("mostly by the "), "{x:?}");
    // OSH Park's own table: nothing to order
    let osh = Fab::of(crate::fab::store::baseline("oshpark").unwrap(), true, None);
    let r = check_for(&usb(0.2286, ""), "limit impedance 20", Some(&osh)); let x = found(&r, "impedance_figures").unwrap(); assert!(x.detail.contains(" by the fab's own table") && x.fix.is_empty(), "{x:?}");
    // turned off, for one net and for all; a limit the interface takes; a fab that is known to be better
    for text in ["auto off tolerance", "auto off tolerance USB_D+", "limit impedance 30", "tolerance track 2\ntolerance laminate 2\ntolerance er 1"] { let r = check_for(&b, text, Some(&jlc())); assert!(found(&r, "impedance_range").is_none() && found(&r, "rules").is_none(), "{text}: {:?}", r.findings) }
    assert!(check_for(&b, "auto off tolerance", Some(&jlc())).figures[0].spread.is_none());
    // no width helps a limit narrower than the fab's own
    let r = check_for(&usb(mid, ""), "limit impedance 5", Some(&jlc())); assert!(found(&r, "impedance_range").is_none() && found(&r, "impedance_figures").unwrap().fix.starts_with("Order the board with impedance control"));
    let r = check(&b, "tolerance track 60\ntolerance glue 3"); assert!(found(&r, "rules").unwrap().detail.contains("60 is not a percentage under 50; line 2: tolerance: no glue"), "{:?}", r.findings);
}
/// U1 feeds U2 over 40 mm of track, and back over another.
fn supplied(w: f64) -> Pcb {
    board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_out"), ("2", 0.0, 5.0, "GND", "power_in")]) + &part("U2", 40.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_in"), ("2", 0.0, 5.0, "GND", "power_in")])
        + &track("+3V3", "F.Cu", w, &[(0.0, 0.0), (40.0, 0.0)]) + &track("GND", "F.Cu", w, &[(0.0, 5.0), (40.0, 5.0)])))
}
#[test] fn a_supply_with_as_little_copper_as_the_fab_may_leave() {
    // a track by itself: a fifth narrower, and 33.4 of its 35 µm
    let b = supplied(0.4);
    let lost = |l: Left| super::supply::Copper::with(&b, b.net("+3V3").unwrap(), 6_000.0, l).solve(&[b.model.board.pads[0].id], &[(b.model.board.pads[2].id, 1.0)]).unwrap();
    let (own, thin) = (lost(Left::default()), lost(Left { least: Some(0.2) }));
    let volts = |s: &super::supply::Solved| s.lost.values().copied().fold(0.0, f64::max);
    let part = 35.0 / 33.4 / 0.8; assert!((volts(&thin) / volts(&own) / part - 1.0).abs() < 0.002, "{} {}", volts(&own), volts(&thin));
    assert!((thin.hot[0].rise / own.hot[0].rise / part.powf(0.725 / 0.44) - 1.0).abs() < 0.002 && thin.hot[0].width == own.hot[0].width);
    // told in the note, and no warning while it stays within the limit
    let r = check_for(&b, "load U2 +3V3 300", Some(&jlc())); let x = found(&r, "supply_voltages").unwrap();
    assert!(x.detail.contains("\nLost at worst, with as little copper as the fab may leave: +3V3 at U2 ") && r.findings.iter().all(|x| x.severity != "warning" || x.rule == "decoupling"), "{:?}", r.findings);
    // 3 % of 3.3 V is 99 mV
    let at = |ma: u32| check_for(&b, &format!("load U2 +3V3 {ma}"), Some(&jlc()));
    let own = r.figures[0].value / 0.3;
    let (under, over) = ((0.099 / own * 0.9 * 1e3) as u32, (0.099 / own * 1.1 * 1e3) as u32);
    let r = at(under); let x = found(&r, "supply_drop_worst").unwrap_or_else(|| panic!("{:?}", r.findings));
    assert!(found(&r, "supply_drop").is_none() && x.title.ends_with(" lost before U2 at worst") && x.detail.starts_with("By the drawing this is within the limit; with tracks 20 % narrower (wide ones 0.1 mm), copper 33 µm thick, and 18 µm on the walls of vias, it is not. "), "{x:?}");
    // too much by the drawing: said once
    let r = at(over); assert!(found(&r, "supply_drop").is_some() && found(&r, "supply_drop_worst").is_none());
    for text in ["auto off tolerance", "auto off tolerance +3V3"] { let r = check_for(&b, &format!("load U2 +3V3 {under}\n{text}"), Some(&jlc())); assert!(r.findings.iter().all(|x| !x.rule.ends_with("_worst")), "{text}") }
}
