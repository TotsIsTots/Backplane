//! The field solver against solutions known in closed form, and the impedance check on small boards.
use super::derive::{self, Report};
use super::derive_tests::{board, part, pair, track, zone, FOUR, TWO};
use super::extract;
use super::impedance::{ohms, Cut, Stack};
use std::f64::consts::PI;

fn near(a: f64, b: f64, by: f64) -> bool { (a - b).abs() <= by * b.abs() }
/// K(k') / K(k), by the arithmetic-geometric mean.
pub(super) fn ratio(k: f64) -> f64 {
    let whole = |k: f64| { let (mut a, mut b) = (1.0f64, (1.0 - k * k).sqrt()); for _ in 0..40 { (a, b) = ((a + b) / 2.0, (a * b).sqrt()) } PI / 2.0 / a };
    whole((1.0 - k * k).sqrt()) / whole(k)
}
const FOIL: f64 = 1e-4;
const BARE: [(f64, f64); 2] = [(0.0, 1.0); 2];
fn sheet() -> Vec<(f64, f64)> { vec![(-1e3, 1e3)] }

/// Thin tracks midway between two planes: exact by conformal mapping, one track and two (Cohn 1955). The edge of a foil without
/// thickness is the hardest place for a grid; real copper is easier.
#[test] fn striplines_are_the_exact_ones() {
    let b = 0.5;
    let s = Stack { copper: vec![(0.0, 0.01), (0.01 + b / 2.0, 0.01 + b / 2.0 + FOIL), (0.01 + b + FOIL, 0.02 + b)], er: vec![4.0, 4.0], mask: BARE };
    for w in [0.1, 0.3, 1.0] {
        let cut = |mate| Cut { layer: 1, line: (0.0, w), mate, still: vec![sheet(), vec![], sheet()], reach: 3.0 };
        let (z, want) = (ohms(&s, &cut(None)).unwrap(), 15.0 * PI * ratio((PI * w / 2.0 / b).tanh())); assert!(near(z, want, 0.015), "{w}: {z} {want}");
        for g in [0.1, 0.3] {
            let (z, want) = (ohms(&s, &cut(Some((w + g, 2.0 * w + g)))).unwrap(), 30.0 * PI * ratio((PI * w / 2.0 / b).tanh() / (PI * (w + g) / 2.0 / b).tanh())); assert!(near(z, want, 0.02), "{w} {g}: {z} {want}");
        }
    }
}
/// Over one plane, half in the laminate and half in air: Hammerstad and Jensen 1980, 0.2 %. And two strips in air with no plane, exactly.
#[test] fn tracks_on_the_surface_are_the_published_ones() {
    for (w, h, er) in [(0.2, 0.2, 4.4), (0.4, 0.2, 4.4), (2.0, 1.5, 4.5f64)] {
        let u: f64 = w / h;
        let a = 1.0 + ((u.powi(4) + (u / 52.0).powi(2)) / (u.powi(4) + 0.432)).ln() / 49.0 + (1.0 + (u / 18.1).powi(3)).ln() / 18.7;
        let ee = (er + 1.0) / 2.0 + (er - 1.0) / 2.0 * (1.0 + 10.0 / u).powf(-a * 0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053));
        let want = 376.73 / 2.0 / PI / ee.sqrt() * ((6.0 + (2.0 * PI - 6.0) * (-(30.666 / u).powf(0.7528)).exp()) / u + (1.0 + 4.0 / u / u).sqrt()).ln();
        let s = Stack { copper: vec![(0.0, FOIL), (FOIL + h, FOIL + h + 0.01)], er: vec![er], mask: BARE };
        let z = ohms(&s, &Cut { layer: 0, line: (0.0, w), mate: None, still: vec![vec![], sheet()], reach: 8.0 * h }).unwrap(); assert!(near(z, want, 0.015), "{w} {h}: {z} {want}");
    }
    let (w, g) = (0.3, 0.2);
    let air = Stack { copper: vec![(0.0, FOIL)], er: vec![], mask: BARE };
    let cut = |mate| Cut { layer: 0, line: (0.0, w), mate, still: vec![vec![]], reach: 8.0 };
    let (z, want) = (ohms(&air, &cut(Some((w + g, 2.0 * w + g)))).unwrap(), 376.73 / ratio(g / (g + 2.0 * w))); assert!(near(z, want, 0.02), "{z} {want}");
    assert_eq!(ohms(&air, &cut(None)), None, "one track and no plane"); assert_eq!(ohms(&air, &cut(Some((w, 2.0 * w)))), None, "tracks that touch");
}
/// What the formulas leave out pulls the impedance down, each by what it should: solder mask a few percent, ground beside a pair far
/// from its plane a lot.
#[test] fn mask_and_poured_ground_count() {
    let s = |mask| Stack { copper: vec![(0.0, 0.035), (1.545, 1.58)], er: vec![4.5], mask: [(mask, 3.3); 2] };
    let z = |s: &Stack, beside: Vec<(f64, f64)>| ohms(s, &Cut { layer: 0, line: (0.0, 0.2), mate: Some((0.35, 0.55)), still: vec![beside, sheet()], reach: 12.0 }).unwrap();
    let (bare, coated, poured) = (z(&s(0.0), vec![]), z(&s(0.02), vec![]), z(&s(0.0), vec![(-99.0, -0.15), (0.7, 99.0)]));
    assert!((0.90..0.985).contains(&(coated / bare)), "{bare} {coated}"); assert!((0.75..0.95).contains(&(poured / bare)), "{bare} {poured}");
}

/// A board's stackup: a 0.2 mm laminate on either side of a thick core.
const STACK: &str = r#"(setup (stackup (layer "F.Mask" (type "Top Solder Mask") (thickness 0.015) (epsilon_r 3.5)) (layer "F.Cu" (type "copper") (thickness 0.035)) (layer "dielectric 1" (type "prepreg") (thickness 0.1) (epsilon_r 4.0) addsublayer (thickness 0.1) (epsilon_r 5.0))
 (layer "In1.Cu" (type "copper") (thickness 0.0175)) (layer "dielectric 2" (type "core") (thickness 1.1)) (layer "In2.Cu" (type "copper") (thickness 0.0175)) (layer "dielectric 3" (type "prepreg") (thickness 0.2) (epsilon_r 4.2)) (layer "B.Cu" (type "copper") (thickness 0.035)) (layer "B.Mask" (type "Bottom Solder Mask") (thickness 0.02))))"#;
#[test] fn the_stackup_is_read() {
    let b = board(FOUR, STACK);
    assert!(b.stacked && near(b.er[0], 2.0 / (1.0 / 4.0 + 1.0 / 5.0), 1e-9) && b.er[1..] == [4.5, 4.2], "{:?}", b.er);
    assert_eq!(b.mask, [(0.015, 3.5), (0.02, 3.3)]); assert_eq!(b.depth, [50_000, 267_500, 1_385_000, 1_620_000]);
    let b = board(TWO, ""); assert!(!b.stacked && b.er == [4.5] && b.mask == [(0.01, 3.3); 2]);
}

fn found<'a>(r: &'a Report, rule: &str) -> Option<&'a super::super::findings::Finding> { r.findings.iter().find(|f| f.rule == rule) }
/// A USB pair 40 mm long over a plane 0.2 mm down, `w` wide and `g` apart.
fn usb(w: f64, g: f64, more: &str) -> extract::Pcb {
    board(FOUR, &(STACK.to_string() + &track("USB_D+", "F.Cu", w, &[(0.0, 0.0), (25.0, 0.0), (35.0, 10.0)]) + &track("USB_D-", "F.Cu", w, &[(0.0, w + g), (25.0 - 0.414 * (w + g), w + g), (35.0 - 0.707 * (w + g), 10.0 + 0.707 * (w + g))]) + &zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0) + more))
}
#[test] fn a_pair_is_held_to_its_interfaces_impedance() {
    let r = derive::check(&usb(0.12, 0.2, ""), "");
    let x = found(&r, "impedance").expect("a finding"); assert!(x.title.starts_with("USB_D+/-: 12") && x.title.ends_with(" Ω, not 90 Ω"), "{}", x.title);
    assert!(x.detail.starts_with("All 39 mm are more than 15 % off") && x.detail.contains("0.12 mm wide and 0.20 mm apart on F.Cu") && x.detail.contains("the nearest plane is on In1.Cu, 0.20 mm away"), "{}", x.detail);
    // the width it advises is right: with it there is nothing to say
    let w: f64 = x.fix.split(" mm wide tracks give 90").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap();
    let r = derive::check(&usb(w, 0.2, ""), "limit impedance 2"); assert!(found(&r, "impedance").is_none(), "{w}: {:?}", r.findings);
    let d = &found(&r, "impedance_figures").unwrap().detail; assert!(d.starts_with("USB_D+/- ") && d.contains(" over 39 mm, 90 wanted"), "{d}"); assert_eq!(r.checked.lines, 1);
    // a person's own figure, by either side of the pair, and the check turned off
    assert!(found(&derive::check(&usb(w, 0.2, ""), "impedance USB_D- 120"), "impedance").unwrap().title.ends_with(", not 120 Ω"));
    assert!(found(&derive::check(&usb(0.12, 0.2, ""), "limit impedance 60"), "impedance").is_none());
    let r = derive::check(&usb(0.12, 0.2, ""), "auto off impedance USB_D+"); assert!(r.findings.iter().all(|f| !f.rule.starts_with("impedance")));
    // the pair's own pads and planes with a slit do not upset it
    let r = derive::check(&usb(w, 0.2, &(zone("GND", "F.Cu", -20.0, -20.0, 60.0, -3.0) + &part("J1", 0.0, 0.0, &[("1", 0.0, 0.0, "USB_D+", "passive")]))), "limit impedance 2"); assert!(found(&r, "impedance").is_none(), "{:?}", r.findings);
}
#[test] fn a_pair_that_parts_and_a_short_one() {
    // 4 mm apart, with ground between: each is a track of its own
    let r = derive::check(&usb(0.12, 4.0, ""), ""); let x = found(&r, "impedance").unwrap();
    assert!(x.detail.contains("not side by side") && x.fix.starts_with("Route the two side by side"), "{x:?}");
    // 8 mm of it is too short to matter, and is still told
    let b = board(FOUR, &(STACK.to_string() + &track("USB_D+", "F.Cu", 0.12, &[(0.0, 0.0), (8.0, 0.0)]) + &track("USB_D-", "F.Cu", 0.12, &[(0.0, 0.3), (8.0, 0.3)]) + &zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0)));
    let r = derive::check(&b, ""); assert!(found(&r, "impedance").is_none() && found(&r, "impedance_figures").unwrap().detail.contains(" over 8 mm, 90 wanted"));
}
#[test] fn a_single_track_is_checked_when_a_person_says_what_it_wants() {
    let b = |plane: &str| board(FOUR, &(STACK.to_string() + &track("ANT", "F.Cu", 0.2, &[(0.0, 0.0), (20.0, 0.0)]) + plane));
    let ground = zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0);
    assert!(derive::check(&b(&ground), "").idle());
    let r = derive::check(&b(&ground), "impedance ANT 50"); let x = found(&r, "impedance").unwrap(); let w = x.fix.split(" mm wide gives 50").next().unwrap().rsplit(' ').next().unwrap().parse::<f64>().unwrap();
    assert!(x.title.starts_with("ANT: 6") && (0.33..0.40).contains(&w), "{x:?}");
    let r = derive::check(&b(""), "impedance ANT 50"); assert!(found(&r, "not_checked").unwrap().detail.contains("impedance of ANT: no plane near it"));
    let r = derive::check(&b(&ground), "impedance NOPE 50\nimpedance ANT 5000\nimpedance ANT"); let d = &found(&r, "rules").unwrap().detail;
    assert!(d.contains("impedance NOPE: no such net") && d.contains("line 2: impedance: 5000 is not one from 10 to 300 ohms") && d.contains("line 3"), "{d}");
}
#[test] fn what_the_figure_rests_on_is_said() {
    // four layers and no stackup: how far the plane is from the tracks is anybody's guess
    let ground = zone("GND", "In1.Cu", -5.0, 0.0, 35.0, 30.0);
    let r = derive::check(&board(FOUR, &pair(&ground, 0.0)), ""); assert!(found(&r, "impedance_figures").is_none() && found(&r, "not_checked").unwrap().detail.contains("the board file has no stackup"));
    // two layers need none, for the board's thickness says it
    let r = derive::check(&board(TWO, &pair(&zone("GND", "B.Cu", -5.0, 0.0, 35.0, 30.0), 0.0)), ""); assert!(found(&r, "impedance").is_some());
    // evenly thick laminate is nobody's stackup
    let ply = |n: &str, t: f64, k: &str| format!("(layer \"{n}\" (type \"{k}\") (thickness {t}))");
    let even = format!("(setup (stackup {}{}{}{}{}{}{}))", ply("F.Cu", 0.035, "copper"), ply("dielectric 1", 0.48, "core"), ply("In1.Cu", 0.035, "copper"), ply("dielectric 2", 0.48, "prepreg"), ply("In2.Cu", 0.035, "copper"), ply("dielectric 3", 0.48, "core"), ply("B.Cu", 0.035, "copper"));
    let r = derive::check(&board(FOUR, &(even.clone() + &pair(&ground, 0.0))), ""); // said once: with the warning when there is one, else in the note
    let thick = |r: &Report| r.findings.iter().filter(|x| x.detail.contains("equally thick (0.48 mm), which few fabs make")).map(|x| x.rule.clone()).collect::<Vec<_>>();
    assert_eq!(thick(&r), ["impedance"]); assert_eq!(thick(&derive::check(&board(FOUR, &(even + &pair(&ground, 0.0))), "limit impedance 900")), ["impedance_figures"]);
    // a pair whose name does not say what it is: its figure, and how to say what it should be
    let clk = STACK.to_string() + &track("CLK_P", "F.Cu", 0.2, &[(0.0, 0.0), (30.0, 0.0)]) + &track("CLK_N", "F.Cu", 0.2, &[(0.0, 0.4), (30.0, 0.4)]) + &zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0);
    let r = derive::check(&board(FOUR, &clk), ""); assert!(found(&r, "impedance").is_none() && found(&r, "impedance_figures").unwrap().detail.contains("What CLK_P/N should have is not known: say it with `impedance NET OHMS`"));
}
#[test] fn interfaces_by_name() {
    for (n, z) in [("USB_D+", 90.0), ("/U1D+", 90.0), ("Net-(J1-D+)", 90.0), ("USB_DP", 90.0), ("SSTX_P", 90.0), ("/HDMI_TX0_P", 100.0), ("ETH_TXP", 100.0), ("/lan/TD+", 100.0), ("LVDS0_P", 100.0), ("PCIE_TX_P", 85.0)] { assert_eq!(derive::wanted(n), Some(z), "{n}") }
    for n in ["CLK_P", "LANE0_P", "TX_P", "DQS0_P"] { assert_eq!(derive::wanted(n), None, "{n}") }
}
/// OSH Park's own impedance tables for its four- and six-layer boards (images on its service pages, read 2026-12-28): the tracks it
/// says are 50, 85, 90 and 100 Ω, and what its field solver predicts for them. (layer, nearest planes, width, pitch, Ω), in mils.
#[test] fn a_fabs_published_impedances_are_met() {
    let osh = crate::fab::store::baseline("oshpark").unwrap();
    let run = |id: &str, rows: &[(usize, &[usize], f64, Option<f64>, f64)]| {
        let mut b = board(if id == "oshpark-4layer" { FOUR } else { super::derive_tests::SIX }, "");
        b = super::made::remade(&b, osh.stackups.iter().find(|s| s.id == id).unwrap());
        // (what it does not say: the thick core is of the thin cores' material, and a usual mask)
        b.er = b.er.iter().map(|e| if *e == 4.5 { 3.66 } else { *e }).collect();
        b.mask = [(0.0152, 3.5); 2];
        let s = derive::stack(&b);
        for (layer, planes, w, pitch, want) in rows {
            let (w, p) = (w * 0.0254, pitch.map(|p| p * 0.0254));
            let still = (0..s.copper.len()).map(|l| if planes.contains(&l) { sheet() } else { vec![] }).collect();
            let z = ohms(&s, &Cut { layer: *layer, line: (0.0, w), mate: p.map(|p| (p, p + w)), still, reach: 3.0 }).unwrap();
            eprintln!("{id} {layer} {w:.3} {p:?}: {z:.1}, published {want} ({:+.1} %)", (z / want - 1.0) * 100.0);
            // (its inner tracks come out 5 % lower here: it does not say how it takes the resin and the slope of their sides)
            assert!(near(z, *want, if *layer == 0 { 0.025 } else { 0.06 }), "{id} {layer} {w:.3} {p:?}: {z:.1} {want}");
        }
    };
    run("oshpark-4layer", &[(0, &[1], 15.0, None, 49.8), (0, &[1], 9.0, Some(14.0), 91.5), (0, &[1], 6.9, Some(12.0), 100.3)]);
    run("oshpark-6layer", &[(0, &[1], 8.3, None, 50.1), (0, &[2], 18.0, None, 49.9), (0, &[1], 7.8, Some(13.0), 84.5), (0, &[1], 6.8, Some(12.0), 89.6), (0, &[1], 5.7, Some(12.0), 100.1),
        (1, &[0, 2], 4.2, None, 50.2), (1, &[0, 2], 4.9, Some(12.0), 89.8), (1, &[0, 2], 4.1, Some(12.0), 99.3), (2, &[1, 3], 6.3, None, 50.0), (2, &[1, 3], 5.9, Some(12.0), 89.9), (2, &[1, 3], 5.0, Some(12.0), 99.1)]);
}
