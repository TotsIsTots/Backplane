//! The heat of filled zones, held against tracks and the formula of a fin.
use super::derive::{check, Report};
use super::derive_tests::{board, part, track, FOUR, TWO};
use super::extract::Pcb;
use super::sheet::short;
use super::spread::Left;
use super::supply::{rise, Copper, Hot};

/// A zone of VCC on a layer, by its corners, fed by U1 (pad 0) and drawn from by U2 (pad 1): both as high as the zone's ends.
fn shape(layer: &str, pts: &[(f64, f64)], a: (f64, f64), b: (f64, f64), pad: (f64, f64)) -> Pcb {
    let xy: String = pts.iter().map(|p| format!("(xy {} {})", p.0, p.1)).collect();
    let bar = |r: &str, at: (f64, f64)| format!("(footprint \"x\" (layer \"F.Cu\") (at {} {}) (property \"Reference\" \"{r}\" (at 0 0)) (pad \"1\" thru_hole rect (at 0 0) (size {} {}) (drill 0.3) (layers \"*.Cu\") (net \"VCC\")))", at.0, at.1, pad.0, pad.1);
    board(FOUR, &(bar("U1", a) + &bar("U2", b) + &format!("(zone (net \"VCC\") (layer \"{layer}\") (filled_polygon (layer \"{layer}\") (pts {xy})))")))
}
/// Two fields of 20 by 20 mm and a neck between them, `w` wide and `len` long, all turned by `turn`.
fn neck(layer: &str, w: f64, len: f64, turn: f64) -> Pcb {
    let (s, c) = turn.sin_cos(); let r = |x: f64, y: f64| (100.0 + x * c - y * s, 100.0 + x * s + y * c);
    let (l, h) = (len / 2.0, w / 2.0);
    shape(layer, &[r(-l - 20.0, -10.0), r(-l, -10.0), r(-l, -h), r(l, -h), r(l, -10.0), r(l + 20.0, -10.0), r(l + 20.0, 10.0), r(l, 10.0), r(l, h), r(-l, h), r(-l, 10.0), r(-l - 20.0, 10.0)], r(-l - 15.0, 0.0), r(l + 15.0, 0.0), (4.0, 4.0))
}
fn hot(b: &Pcb, amps: f64, cells: f64) -> Vec<Hot> { let c = Copper::with(b, 1, cells, Left::default()); let s = c.solve(&[0], &[(1, amps)]).expect("solved"); c.zones(&s, 1.0) }
fn near(a: f64, b: f64, by: f64) -> bool { (a - b).abs() <= by * b.abs() }

#[test] fn a_long_neck_is_as_warm_as_a_track() {
    for (layer, inner, w, turn) in [("F.Cu", false, 2.0, 0.0), ("In1.Cu", true, 2.0, 0.0), ("F.Cu", false, 1.13, 0.0), ("F.Cu", false, 2.0, 0.4)] {
        let b = neck(layer, w, 100.0, turn); let amps = if inner { 2.0 } else { 4.0 };
        let v = hot(&b, amps, 12_000.0); let want = rise(amps, w * 0.035, inner);
        eprintln!("{layer} {w} {turn}: {:.2} °C at {:?}, {:.2} mm, {:.2} A; a track {want:.2}", v[0].rise, v[0].at, v[0].width, v[0].amps);
        assert!(// (a slanted one's edges are steps)
            near(v[0].rise, want, if turn > 0.0 { 0.12 } else { 0.07 }) && near(v[0].width, w, 0.03) && near(v[0].amps, amps, if turn > 0.0 { 0.06 } else { 0.01 }) && v[0].zone, "{v:?}");
        assert_eq!(v.iter().filter(|h| h.rise > want / 2.0).count(), 1, "one hill, told once: {v:?}");
    }
}
#[test] fn a_short_neck_is_cooled_by_the_copper_at_its_ends() {
    // 2 mm wide at 6 A: what a separate program finds of the same shape on a grid of its own (25.7 for a neck of 100 mm)
    let long = rise(6.0, 0.07, false);
    for (len, want) in [(2.0, 2.50), (8.0, 6.62), (25.0, 17.59)] {
        let v = hot(&neck("F.Cu", 2.0, len, 0.0), 6.0, 10_000.0);
        eprintln!("{len} mm: {:.2} °C, {want} wanted, a track {long:.2}", v[0].rise);
        // (and never less than a fin with its ends held cool)
        assert!(near(v[0].rise, want, 0.12) && v[0].rise > long * short(len, 0.035, 2.0, 6.0, long) * 0.95, "{v:?}");
    }
    assert!(short(500.0, 0.035, 2.0, 6.0, long) > 0.999 && short(0.1, 0.035, 2.0, 6.0, long) < 0.01);
}
#[test] fn a_neck_thinner_than_a_square_is_found() {
    // squares of half a millimetre, and a neck of 0.3
    let b = neck("F.Cu", 0.3, 4.0, 0.0);
    let (fine, coarse) = (hot(&b, 1.5, 20_000.0), hot(&b, 1.5, 3_000.0));
    eprintln!("fine {:?}\ncoarse {:?}", fine[0], coarse[0]);
    assert!(near(coarse[0].width, 0.3, 0.05) && near(coarse[0].amps, 1.5, 0.05) && near(coarse[0].rise, fine[0].rise, 0.35));
}
#[test] fn a_wide_zone_is_cool_round_its_vias() {
    let b = shape("F.Cu", &[(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)], (10.0, 20.0), (30.0, 20.0), (0.6, 0.6));
    let v = hot(&b, 5.0, 10_000.0); assert!(v.iter().all(|h| h.rise < 5.0), "{v:?}");
}
fn found<'a>(r: &'a Report, rule: &str) -> Option<&'a super::super::findings::Finding> { r.findings.iter().find(|f| f.rule == rule) }
#[test] fn a_narrow_zone_is_a_finding() {
    let b = neck("F.Cu", 1.0, 30.0, 0.0);
    let r = check(&b, "source VCC U1.1\nvoltage VCC 5\nlimit drop 90\nload U2 VCC 5000"); let x = found(&r, "supply_heat").unwrap_or_else(|| panic!("{:?}", r.findings));
    assert!(x.detail.starts_with("The zone on F.Cu, 1.00 mm wide near (") && x.detail.contains(" carries 5.00 A, which warms it by about ") && x.detail.contains("needs it about ") && x.fix.starts_with("Move what cuts into the zone there"), "{x:?}");
    // as wide as it asks for it passes
    let need: f64 = x.detail.split("needs it about ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let r = check(&neck("F.Cu", need + 0.2, 30.0, 0.0), "source VCC U1.1\nvoltage VCC 5\nlimit drop 90\nload U2 VCC 5000\nauto off tolerance"); assert!(found(&r, "supply_heat").is_none(), "{need}: {:?}", r.findings);
    assert!(found(&check(&b, "source VCC U1.1\nlimit drop 90\nload U2 VCC 5000\nauto off heat"), "supply_heat").is_none());
    // a track in the open is still told as one
    let b = board(TWO, &(part("U1", 0.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_out")]) + &part("U2", 40.0, 0.0, &[("1", 0.0, 0.0, "VCC", "power_in")]) + &track("VCC", "F.Cu", 0.5, &[(0.0, 0.0), (40.0, 0.0)])));
    assert!(found(&check(&b, "load U2 VCC 4000"), "supply_heat").unwrap().detail.starts_with("The 0.50 mm track"));
}
