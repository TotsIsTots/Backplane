//! A board held against the builds its fab makes.
use super::derive::{check, check_for, Report};
use super::derive_tests::{board, part, track, zone, FOUR, TWO};
use super::extract::Pcb;
use super::made::Fab;
use super::super::findings::Finding;

fn fab(id: &str, picked: bool, stackup: Option<&str>) -> Fab { Fab { id: id.into(), picked, stackup: stackup.map(String::from), all: crate::fab::store::baseline(id).unwrap().stackups } }
fn found<'a>(r: &'a Report, rule: &str) -> Option<&'a Finding> { r.findings.iter().find(|f| f.rule == rule) }
/// A stackup of four layers as a board file has it: outer and inner copper, and the three sheets between with their permittivity.
fn four(outer: f64, inner: f64, d: [(f64, f64); 3]) -> String {
    let cu = |n: &str, t: f64| format!("(layer \"{n}\" (type \"copper\") (thickness {t}))");
    let di = |k: usize| format!("(layer \"dielectric {}\" (type \"core\") (thickness {}) (epsilon_r {}))", k + 1, d[k].0, d[k].1);
    format!("(setup (stackup {}{}{}{}{}{}{}))", cu("F.Cu", outer), di(0), cu("In1.Cu", inner), di(1), cu("In2.Cu", inner), di(2), cu("B.Cu", outer))
}
/// KiCad's own for a new board of four layers.
fn kicad() -> String { four(0.035, 0.035, [(0.48, 4.5); 3]) }
fn thin(h: f64, er: f64, core: f64) -> String { four(0.035, 0.0152, [(h, er), (core, 4.6), (h, er)]) }
/// A USB pair `w` wide and 0.2 mm apart, over a plane on In1.Cu.
fn usb(stackup: &str, w: f64, more: &str) -> Pcb {
    board(FOUR, &(stackup.to_string() + &track("USB_D+", "F.Cu", w, &[(0.0, 0.0), (30.0, 0.0)]) + &track("USB_D-", "F.Cu", w, &[(0.0, w + 0.2), (30.0, w + 0.2)]) + &zone("GND", "In1.Cu", -20.0, -20.0, 60.0, 40.0) + more))
}
fn ohms(r: &Report) -> f64 { r.figures.iter().find(|f| f.name == "USB_D+/-").unwrap().value }

#[test] fn a_stackup_no_fab_makes_is_said_with_what_it_changes() {
    let b = usb(&kicad(), 0.2, "");
    let (jlc, osh) = (fab("jlcpcb", false, None), fab("oshpark", true, None));
    // no fab chosen: the file's figures stay, and the usual fab's are told
    let r = check_for(&b, "", Some(&jlc)); let x = found(&r, "stackup").expect("a finding");
    assert_eq!((x.severity.as_str(), x.title.as_str()), ("warning", "Stackup is not the fab's"));
    assert!(x.detail.starts_with("The board file's stackup is none that jlcpcb publishes. Its usual one for such a board, JLC04161H-7628, has 0.21 mm from F.Cu to In1.Cu and In2.Cu to B.Cu (the file 0.48 mm); 1.06 mm from In1.Cu to In2.Cu (the file 0.48 mm); 15 µm copper on In1.Cu and In2.Cu (the file 35 µm). Made so: ") && x.detail.ends_with("so jlcpcb is taken: choose another in the Fab tab."), "{}", x.detail);
    assert_eq!(ohms(&r), ohms(&check(&b, "")));
    let made = ohms(&check(&usb(&thin(0.2104, 4.4, 1.065), 0.2, ""), ""));
    assert!(x.detail.contains(&format!("Made so: USB_D+/- {made:.0} Ω, not {:.0} Ω.", ohms(&r))), "{made} {}", x.detail);
    assert!(x.fix.contains("F.Cu 0.035 mm, prepreg 7628 0.2104 mm εr 4.4, In1.Cu 0.0152 mm, core 1.065 mm εr 4.6"), "{}", x.fix);
    // the other sentence about such a stackup is not needed then
    assert!(r.findings.iter().all(|x| !x.detail.contains("which few fabs make")));
    // a fab somebody chose makes the board: the checks are of its build, the file's figures are told
    let r = check_for(&b, "", Some(&osh)); let x = found(&r, "stackup").unwrap();
    assert!(x.detail.contains("The figures of these checks are for oshpark-4layer; by the file they would be: USB_D+/- ") && x.detail.contains("εr 3.61 from F.Cu to In1.Cu and In2.Cu to B.Cu (the file 4.50)") && !x.detail.contains("Fab tab"), "{x:?}");
    let osh_own = ohms(&check(&usb(&four(0.0432, 0.0175, [(0.1999, 3.61), (0.9906, 4.5), (0.1999, 3.61)]), 0.2, ""), "")); assert!((ohms(&r) / osh_own - 1.0).abs() < 0.01, "{} {osh_own}", ohms(&r));
    assert!(osh_own > made + 3.0, "the lower permittivity");
    // turned off, it is as without a fab
    assert!(found(&check_for(&b, "auto off stackup", Some(&osh)), "stackup").is_none());
}
#[test] fn a_stackup_the_fab_makes_is_right_as_it_is() {
    let jlc = fab("jlcpcb", false, None);
    // as published, and as people write it: round figures, 18 µm for half an ounce, KiCad's 4.5
    for s in [thin(0.2104, 4.4, 1.065), four(0.035, 0.018, [(0.2, 4.5), (1.13, 4.5), (0.2, 4.5)])] { let r = check_for(&usb(&s, 0.3, ""), "", Some(&jlc)); assert!(found(&r, "stackup").is_none(), "{:?}", r.findings) }
    // nor is anything said where nothing rests on it
    assert!(check_for(&board(FOUR, &(kicad() + &track("LED", "F.Cu", 0.2, &[(0.0, 0.0), (30.0, 0.0)]))), "", Some(&jlc)).idle());
    // OSH Park's own, as KiCad has it once entered: its thickness is what the sheets add up to
    let mut b = usb(&four(0.0432, 0.0175, [(0.1999, 3.61), (0.9906, 3.66), (0.1999, 3.61)]), 0.3, ""); b.thickness = 1_542_000;
    let r = check_for(&b, "", Some(&fab("oshpark", true, None))); assert!(r.findings.iter().all(|x| x.rule != "stackup" && x.rule != "not_checked"), "{:?}", r.findings);
}
#[test] fn one_the_fab_makes_only_when_asked_is_to_be_ordered() {
    let b = usb(&thin(0.0994, 4.1, 1.265), 0.15, "");
    let r = check_for(&b, "", Some(&fab("jlcpcb", false, None))); let x = found(&r, "stackup").unwrap();
    assert_eq!((x.severity.as_str(), x.title.as_str()), ("info", "Order this board as JLC04161H-3313"));
    assert!(x.detail.contains("jlcpcb makes JLC04161H-7628, and with that: USB_D+/- ") && x.detail.contains("; and then there is: USB_D+/-: "), "{}", x.detail);
    assert!(found(&check_for(&b, "", Some(&fab("jlcpcb", true, Some("JLC04161H-3313")))), "stackup").is_none(), "picked already");
}
#[test] fn a_board_without_a_stackup_is_checked_as_the_fab_makes_it() {
    let r = check_for(&usb("", 0.2, ""), "", Some(&fab("jlcpcb", false, None))); let x = found(&r, "stackup").unwrap();
    assert_eq!((x.severity.as_str(), x.title.as_str()), ("info", "No stackup in the board file: JLC04161H-7628 is taken"));
    assert_eq!(ohms(&r), ohms(&check(&usb(&thin(0.2104, 4.4, 1.065), 0.2, ""), ""))); assert!(found(&r, "not_checked").is_none());
    // no build of the fab's is known for it: as before, and said
    let mut b = usb(&kicad(), 0.2, ""); b.thickness = 800_000;
    let r = check_for(&b, "", Some(&fab("jlcpcb", false, None)));
    assert!(found(&r, "stackup").is_none() && found(&r, "not_checked").unwrap().detail.contains("no published one of the fab (jlcpcb) for 4 layers and 0.8 mm"), "{:?}", r.findings);
}
#[test] fn another_build_that_suits_the_tracks_is_named() {
    // right for a thin sheet and far off over the usual one: nothing need be routed again
    let b = usb(&thin(0.2104, 4.4, 1.065), 0.15, "");
    let r = check_for(&b, "", Some(&fab("jlcpcb", true, None))); let x = found(&r, "impedance").unwrap();
    let id = x.fix.strip_prefix("The fab's ").unwrap_or_else(|| panic!("{}", x.fix)).split(' ').next().unwrap().to_string();
    assert!(x.fix.contains("with the tracks as they are: choose it when you order") && x.fix.contains(". Or: With the same gap"), "{}", x.fix);
    // and it does suit them
    let r = check_for(&usb("", 0.15, ""), "", Some(&fab("jlcpcb", true, Some(&id)))); assert!(found(&r, "impedance").is_none(), "{id}: {:?}", r.findings);
    // a fab of one build has no other
    let r = check_for(&usb(&kicad(), 0.12, ""), "", Some(&fab("oshpark", true, None))); assert!(found(&r, "impedance").unwrap().fix.starts_with("With the same gap"));
}
#[test] fn thinner_inner_copper_loses_more() {
    let b = |s: &str| board(FOUR, &(s.to_string() + &part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_out")]) + &part("U2", 40.0, 0.0, &[("1", 0.0, 0.0, "+3V3", "power_in")]) + &track("+3V3", "In1.Cu", 0.5, &[(0.0, 0.0), (40.0, 0.0)])
        + "(via (at 0 0) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"+3V3\")) (via (at 40 0) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"+3V3\"))"));
    let r = check_for(&b(&kicad()), "load U2 +3V3 500", Some(&fab("jlcpcb", false, None))); let x = found(&r, "stackup").unwrap();
    let lost = |r: &Report| r.figures.iter().find(|f| f.name == "+3V3 at U2").unwrap().value;
    let (own, made) = (lost(&r), lost(&check(&b(&thin(0.2104, 4.4, 1.065)), "load U2 +3V3 500")));
    assert!((2.0..2.4).contains(&(made / own)) && x.severity == "info" && x.detail.contains(&format!("+3V3 at U2 {:.0} mV lost, not {:.0} mV", made * 1e3, own * 1e3)), "{own} {made} {}", x.detail);
}
#[test] fn two_layers_need_no_stackup() {
    let b = |more: &str| board(TWO, &(track("USB_D+", "F.Cu", 0.3, &[(0.0, 0.0), (30.0, 0.0)]) + &track("USB_D-", "F.Cu", 0.3, &[(0.0, 0.5), (30.0, 0.5)]) + &zone("GND", "B.Cu", -20.0, -20.0, 60.0, 40.0) + more));
    for id in ["oshpark", "jlcpcb"] { let r = check_for(&b(""), "", Some(&fab(id, true, None))); assert!(r.findings.iter().all(|x| x.rule != "stackup" && x.rule != "not_checked"), "{id}: {:?}", r.findings) }
}
