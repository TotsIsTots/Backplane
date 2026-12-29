//! A KiCad the person opened themselves (KiCad's own 9 or 10, not one Backplane started): a finding, part, pin or net picked in Backplane
//! is selected and zoomed to there (docs/embedded-editors.md, "A KiCad you opened yourself").
//!
//! Only that. It is never a route for edits (`embed::gui_route` does not know it): its unsaved changes are the person's.
//! KiCad's API listens at `<temp>/kicad/api.sock` (a second KiCad at `api-<pid>.sock`) once Preferences > Plugins > "Enable KiCad API" is on; it is
//! off as KiCad comes. A board another program holds open while no API answers gets the answer `note: "api_off"`, and the client says how.
//! KiCad's own API selects by item id, not by name, so the ids are read from the board's file. Its schematic editor takes no selection, but the
//! board editor's "Select on Schematic" passes one on.
use super::{canonical, embed, kipc, locks, nng, proto, sexpr::{self, Sx}, xprobe::Names};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, time::Duration};

/// What to show in the KiCad that has `pcb` open.
#[derive(Clone, Debug, Default)]
pub struct Want {
    /// The items by id, when a finding has them; else they are looked up by name.
    pub ids: Vec<String>,
    pub names: Names,
    /// Where on the board, in mm, for a net: its nearest piece is shown and not the whole net.
    pub at: Option<[f64; 2]>,
    /// Shown on the schematic too (where that is open in the same KiCad).
    pub sch: bool,
    pub zoom: bool,
}

/// The item ids a request gives (a report says "no item" with an id of zeros).
pub fn ids(v: &Value) -> Vec<String> {
    let ok = |s: &&str| s.len() == 36 && s.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') && s.bytes().any(|c| !matches!(c, b'0' | b'-'));
    v.as_array().into_iter().flatten().filter_map(|i| i.as_str()).filter(ok).take(MOST).map(String::from).collect()
}

const WAIT: Duration = Duration::from_millis(1500);
/// More than anyone looks at; a ground net can have many thousand pieces.
const MOST: usize = 2000;

/// Where KiCad's API listens. (Not in tests: they must not reach a KiCad someone has open.)
fn places() -> Vec<String> {
    if cfg!(test) { return vec![] }
    let mut dirs = vec![];
    if !cfg!(target_os = "macos") { dirs.push(std::env::temp_dir()) }
    // (the hub's own temp folder can be another than the one KiCad was started with)
    if cfg!(unix) && !dirs.iter().any(|d| d == std::path::Path::new("/tmp")) { dirs.push("/tmp".into()) }
    dirs.into_iter().map(|d| d.join("kicad").join("api.sock").to_string_lossy().into_owned()).collect()
}

async fn ask(req: &mut nng::Req, ty: &str, msg: Value) -> Result<Value, String> {
    let schema = proto::builtin();
    let body = proto::encode_request(&schema, &format!("kiapi.common.commands.{ty}"), &msg, "", "backplane")?;
    let bytes = tokio::time::timeout(WAIT, req.request(&body)).await.map_err(|_| "KiCad did not answer".to_string())??;
    match proto::decode_response(&schema, &bytes)? {
        proto::Reply::Ok { message, .. } => Ok(message),
        proto::Reply::Err { status, error, .. } if status == "AS_BUSY" => Err(format!("KiCad is busy: {}", if error.is_empty() { "a dialog is open" } else { &error })),
        proto::Reply::Err { status, error, .. } => Err(if error.is_empty() { status } else { error }),
    }
}

/// Whether an open document (GetOpenDocuments) is this board.
fn is_board(doc: &Value, pcb: &str) -> bool {
    let (Some(dir), Some(name)) = (doc["project"]["path"].as_str(), doc["board_filename"].as_str()) else { return false };
    !dir.is_empty() && !name.is_empty() && canonical::same_file(&std::path::Path::new(dir).join(name).to_string_lossy()) == canonical::same_file(pcb)
}

/// The KiCad with this board open and the document as it names it; and whether any KiCad's API is on (one that takes the connection and then
/// says nothing has a message open: there is nothing to turn on).
async fn find(places: &[String], pcb: &str) -> (Option<(nng::Req, Value)>, bool) {
    let mut on = false;
    for place in places {
        let mut socks: Vec<String> = kipc::sockets_at(place).into_keys().collect(); socks.sort();
        for sock in socks {
            let Ok(Ok(mut req)) = tokio::time::timeout(WAIT, nng::Req::dial(&sock)).await else { continue };
            on = true;
            let docs = ask(&mut req, "GetOpenDocuments", json!({"type": "DOCTYPE_PCB"})).await;
            let doc = docs.ok().and_then(|d| d["documents"].as_array()?.iter().find(|d| is_board(d, pcb)).cloned());
            if let Some(d) = doc { return (Some((req, d)), true) }
        }
    }
    (None, on)
}

/// Whether a KiCad on this machine that Backplane did not start has the board open.
fn held_elsewhere(pcb: &str) -> bool {
    matches!(embed::lock_verdict(pcb), locks::Verdict::Foreign { .. }) && locks::inspect(pcb).is_some_and(|s| s.held == Some(true))
}

/// Select `want` in the person's own KiCad: `{kicad, via, found, not_found}`; `kicad` false when none has the board open.
/// A KiCad that has it and refuses (a dialog is open in it) is `why`, no failure: Backplane's viewers show the pick all the same.
pub async fn select(pcb: &str, want: Want) -> Value {
    if pcb.is_empty() || crate::copy::on() { return json!({"kicad": false}) }
    select_at(&places(), pcb, want).await
}
async fn select_at(places: &[String], pcb: &str, want: Want) -> Value {
    let (open, on) = find(places, pcb).await;
    let Some((mut req, doc)) = open else {
        let file = pcb.to_string();
        let off = !on && tokio::task::spawn_blocking(move || held_elsewhere(&file)).await.unwrap_or(false);
        return if off { json!({"kicad": false, "note": "api_off"}) } else { json!({"kicad": false}) }
    };
    let said = |found: &Names, missing: &Names| json!({"kicad": true, "via": "outside", "found": found.to_json(), "not_found": missing.to_json()});
    match show(&mut req, &doc, pcb, &want).await {
        Ok((found, missing)) => said(&found, &missing),
        Err(e) => { let mut v = said(&Names::default(), &want.names); v["why"] = json!(e); v }
    }
}
/// The names of `want` that are shown now, and those that are not on the board.
async fn show(req: &mut nng::Req, doc: &Value, pcb: &str, want: &Want) -> Result<(Names, Names), String> {
    let (file, w) = (pcb.to_string(), want.clone());
    let (ids, found, missing) = tokio::task::spawn_blocking(move || {
        let b = std::fs::read(&file);
        // (ids need no file: one that cannot be read costs only what goes with a lone one)
        let mut got = if !w.ids.is_empty() { (w.ids, w.names, Names::default()) } else { items(b.as_ref().map_err(|e| std::io::Error::new(e.kind(), e.to_string()))?, &w.names, w.at) };
        if let (Ok(b), [one]) = (&b, &got.0[..]) { if let Some(i) = beside(b, one) { got.0.push(i) } }
        Ok::<_, std::io::Error>(got)
    }).await.map_err(|e| e.to_string())?.map_err(|e| format!("the board could not be read: {e}"))?;
    if ids.is_empty() { return Ok((found, missing)) }
    let header = json!({"document": doc});
    ask(req, "ClearSelection", json!({"header": header})).await?;
    let got = ask(req, "AddToSelection", json!({"header": header, "items": ids.iter().take(MOST).map(|i| json!({"value": i})).collect::<Vec<_>>()})).await?;
    // the board on screen no longer has them
    if got["items"].as_array().map_or(true, |a| a.is_empty()) { return Ok((Names::default(), want.names.clone())) }
    // (selected already: a view that does not follow is no failure)
    if want.zoom { let _ = ask(req, "RunAction", json!({"action": "common.Control.zoomFitSelection"})).await; }
    if want.sch { let _ = ask(req, "RunAction", json!({"action": "pcbnew.InteractiveSelection.SelectOnSchematic"})).await; }
    Ok((found, missing))
}

/// An item's id as the file has it (`tstamp` before KiCad 8).
fn id_of(x: &Sx) -> Option<String> { let u = [x.attr("uuid"), x.attr("tstamp")].into_iter().find(|u| !u.is_empty())?; Some(u.to_string()) }
/// The net an item names: `(net "NAME")` in KiCad 10, `(net N "NAME")` or `(net N)` with a table up top before.
fn on_net<'a>(x: &'a Sx, table: &'a HashMap<String, String>) -> &'a str {
    let n = x.get("net");
    if !n.arg(1).is_empty() { return n.arg(1) }
    match n.args().first() { Some(Sx::Atom(a)) => table.get(&**a).map_or(&**a, |s| s.as_str()), _ => n.arg(0) }
}
fn reference<'a>(fp: &'a Sx) -> &'a str {
    fp.all("property").find(|p| p.arg(0) == "Reference").or_else(|| fp.all("fp_text").find(|p| p.arg(0) == "reference")).map_or("", |p| p.arg(1))
}
fn point(x: &Sx, k: &str) -> Option<[f64; 2]> { let p = x.get(k); Some([p.arg(0).parse().ok()?, p.arg(1).parse().ok()?]) }
/// How far a track, arc or via is from a place.
fn away(x: &Sx, at: [f64; 2]) -> f64 {
    let pts: Vec<[f64; 2]> = ["start", "mid", "end", "at"].iter().filter_map(|k| point(x, k)).collect();
    let line = |a: [f64; 2], b: [f64; 2]| {
        let (d, p) = ([b[0] - a[0], b[1] - a[1]], [at[0] - a[0], at[1] - a[1]]);
        let l = d[0] * d[0] + d[1] * d[1];
        let t = if l > 0.0 { ((p[0] * d[0] + p[1] * d[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
        (p[0] - t * d[0]).hypot(p[1] - t * d[1])
    };
    match pts.len() { 0 => f64::MAX, 1 => line(pts[0], pts[0]), _ => pts.windows(2).map(|w| line(w[0], w[1])).fold(f64::MAX, f64::min) }
}

/// The ids of the items with these names in a board's file, and which names it has and has not. A part is its footprint; a pin its pad; a net its
/// tracks, vias and zones (its pads where it has none), or with `at` its one piece nearest there.
fn items(board: &[u8], n: &Names, at: Option<[f64; 2]>) -> (Vec<String>, Names, Names) {
    let whole = sexpr::mended(board);
    let (mut ids, mut has, mut pads) = (vec![], HashSet::new(), HashMap::<&str, Vec<String>>::new());
    let mut near: HashMap<&str, (f64, String)> = HashMap::new();
    let mut table: HashMap<String, String> = HashMap::new();
    let net_of = |name: &str| n.nets.iter().find(|x| *x == name).map(|s| s.as_str());
    for f in sexpr::forms(&whole).unwrap_or_default() {
        let head = |h: &str| f[1..].starts_with(h.as_bytes()) && f.get(1 + h.len()).is_some_and(|c| c.is_ascii_whitespace());
        if head("net") { let x = sexpr::parse(f); table.insert(x.arg(0).into(), x.arg(1).into()); continue }
        if head("footprint") || head("module") {
            let x = sexpr::parse(f); let r = reference(&x);
            if n.references.iter().any(|w| w == r) { if let Some(i) = id_of(&x) { ids.push(i); has.insert(r.to_string()); } }
            for p in x.all("pad") {
                let name = format!("{r}.{}", p.arg(0));
                let (pin, net) = (n.pins.contains(&name), net_of(on_net(p, &table)));
                if !pin && net.is_none() { continue }
                let Some(i) = id_of(p) else { continue };
                if let Some(net) = net { pads.entry(net).or_default().push(i.clone()) }
                if pin { ids.push(i); has.insert(name); }
            }
            continue
        }
        let track = head("segment") || head("arc") || head("via");
        if n.nets.is_empty() || !(track || head("zone")) { continue }
        let x = sexpr::parse(f);
        // (a zone before KiCad 10 has its net's number and, apart, its name)
        let named = x.attr("net_name");
        let Some(net) = net_of(if named.is_empty() { on_net(&x, &table) } else { named }) else { continue };
        let Some(i) = id_of(&x) else { continue };
        match at {
            // (any track is nearer than a zone, whose outline says little of where it is)
            Some(at) => { let d = if track { away(&x, at) } else { f64::MAX }; let e = near.entry(net).or_insert((f64::INFINITY, String::new())); if d < e.0 { *e = (d, i) } }
            None => { ids.push(i); has.insert(net.to_string()); }
        }
    }
    for net in &n.nets {
        if let Some((_, i)) = near.remove(net.as_str()) { ids.push(i); has.insert(net.clone()); }
        if !has.contains(net) { if let Some(p) = pads.remove(net.as_str()) { ids.extend(p); has.insert(net.clone()); } }
    }
    let split = |v: &[String]| -> (Vec<String>, Vec<String>) { v.iter().cloned().partition(|x| has.contains(x)) };
    let ((r, r0), (p, p0), (w, w0)) = (split(&n.references), split(&n.pins), split(&n.nets));
    let mut seen = HashSet::new(); ids.retain(|i| seen.insert(i.clone()));
    (ids, Names { references: r, pins: p, nets: w }, Names { references: r0, pins: p0, nets: w0 })
}

/// What to select along with the pad or zone `id` on a KiCad 9 board: the reference text of the pad's part, a track, via or pad on the zone's net.
/// KiCad 9 starts its point editor on a pad or zone selected alone, and its API then refuses everything ("KiCad is busy") until Esc is pressed.
fn beside(board: &[u8], id: &str) -> Option<String> {
    let whole = sexpr::mended(board);
    let forms = sexpr::forms(&whole).unwrap_or_default();
    let head = |f: &[u8], h: &str| f[1..].starts_with(h.as_bytes()) && f.get(1 + h.len()).is_some_and(|c| c.is_ascii_whitespace());
    // (KiCad 10 writes 2025 and later, and does not do this)
    if forms.iter().find(|f| head(f, "version")).and_then(|f| sexpr::parse(f).arg(0).parse::<u32>().ok())? > 20241229 { return None }
    let has = |f: &[u8]| f.windows(id.len()).any(|w| w == id.as_bytes());
    let f = forms.iter().find(|f| (head(f, "footprint") || head(f, "zone")) && has(f))?;
    let x = sexpr::parse(f);
    if head(f, "footprint") {
        if !x.all("pad").any(|p| id_of(p).as_deref() == Some(id)) { return None }
        return x.all("property").find(|p| p.arg(0) == "Reference").and_then(id_of);
    }
    if id_of(&x).as_deref() != Some(id) { return None }
    let net = x.get("net").arg(0).to_string();
    let track = forms.iter().filter(|f| head(f, "segment") || head(f, "arc") || head(f, "via")).map(|f| sexpr::parse(f)).find(|t| t.get("net").arg(0) == net).and_then(|t| id_of(&t));
    track.or_else(|| forms.iter().filter(|f| head(f, "footprint")).find_map(|f| { let x = sexpr::parse(f); let p = x.all("pad").find(|p| p.get("net").arg(0) == net).and_then(id_of); p }))
}

#[cfg(test)]
mod tests {
    use super::{super::nng::tests as stand_in, *};

    const TEN: &str = r#"(kicad_pcb (version 20260206)
      (footprint "R" (uuid "f-r1") (at 10 10) (property "Reference" "R1" (at 0 0)) (pad "1" smd rect (at 0 0) (net "GND") (uuid "p-r1-1")) (pad "2" smd rect (at 1 0) (net "SDA") (uuid "p-r1-2")))
      (footprint "U" (uuid "f-u1") (property "Reference" "U1") (pad "1" smd rect (net "SDA") (uuid "p-u1-1")) (pad "2" smd rect (net "LONE") (uuid "p-u1-2")))
      (segment (start 0 0) (end 10 0) (net "SDA") (uuid "t-a"))
      (segment (start 10 0) (end 10 20) (net "SDA") (uuid "t-b"))
      (via (at 30 30) (net "SDA") (uuid "v-a"))
      (zone (net "GND") (uuid "z-a") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))))"#;
    const NINE: &str = r#"(kicad_pcb (version 20241229) (net 0 "") (net 1 "GND") (net 2 "SDA")
      (footprint "R" (tstamp f-r1) (fp_text reference "R1") (pad "1" smd rect (net 1 "GND") (uuid "p-r1-1")))
      (arc (start 0 0) (mid 5 5) (end 10 0) (net 2) (uuid "t-a")) (zone (net 1) (net_name "GND") (uuid "z-a")))"#;
    fn names(r: &[&str], p: &[&str], n: &[&str]) -> Names { let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect(); Names { references: v(r), pins: v(p), nets: v(n) } }

    #[test] fn names_are_found_in_the_boards_file() {
        let ids = |b: &str, n: Names, at| items(b.as_bytes(), &n, at).0;
        assert_eq!(ids(TEN, names(&["R1"], &[], &[]), None), ["f-r1"]);
        assert_eq!(ids(TEN, names(&[], &["U1.1"], &[]), None), ["p-u1-1"]);
        assert_eq!(ids(TEN, names(&[], &[], &["SDA"]), None), ["t-a", "t-b", "v-a"]);
        assert_eq!(ids(TEN, names(&[], &[], &["GND"]), None), ["z-a"], "an outer zone alone");
        assert_eq!(ids(TEN, names(&[], &[], &["LONE"]), None), ["p-u1-2"], "no copper but its pad");
        // a place on a net: its one piece there
        assert_eq!(ids(TEN, names(&[], &[], &["SDA"]), Some([9.0, 15.0])), ["t-b"]);
        assert_eq!(ids(TEN, names(&[], &[], &["SDA"]), Some([29.0, 31.0])), ["v-a"]);
        assert_eq!(ids(TEN, names(&[], &[], &["GND"]), Some([0.5, 0.5])), ["z-a"]);
        // KiCad 9 and before: nets by number, a part by its older words
        assert_eq!(ids(NINE, names(&["R1"], &[], &["SDA", "GND"]), None), ["f-r1", "t-a", "z-a"]);
        let (none, found, missing) = items(TEN.as_bytes(), &names(&["R9"], &["R1.7"], &["VCC"]), None);
        assert!(none.is_empty() && found.is_empty()); assert_eq!(missing, names(&["R9"], &["R1.7"], &["VCC"]));
        assert!(items(b"(kicad_pcb (footprint", &names(&["R1"], &[], &[]), None).0.is_empty(), "a board half written");
    }

    #[test] fn a_lone_pad_or_zone_on_a_kicad_9_board_gets_company() {
        const B: &str = r#"(kicad_pcb (version 20241229) (net 1 "GND") (net 2 "SDA") (net 3 "LONE")
          (footprint "R" (uuid "f-r1") (property "Reference" "R1" (uuid "x-r1")) (pad "1" smd rect (net 3 "LONE") (uuid "p-r1-1")))
          (segment (start 0 0) (end 1 0) (net 2) (uuid "t-a")) (via (at 1 1) (net 1) (uuid "v-a"))
          (zone (net 1) (net_name "GND") (uuid "z-a")) (zone (net 3) (net_name "LONE") (uuid "z-b")) (zone (net 0) (net_name "") (uuid "z-c")))"#;
        let of = |id| beside(B.as_bytes(), id);
        assert_eq!((of("p-r1-1").as_deref(), of("z-a").as_deref(), of("z-b").as_deref()), (Some("x-r1"), Some("v-a"), Some("p-r1-1")));
        for id in ["f-r1", "x-r1", "t-a", "v-a", "z-c", "gone"] { assert_eq!(of(id), None, "{id}"); }
        assert_eq!(beside(B.replace("20241229", "20260206").as_bytes(), "p-r1-1"), None, "KiCad 10 needs none");
    }

    #[derive(Clone, PartialEq, prost::Message)] struct Any { #[prost(string, tag = "1")] type_url: String, #[prost(bytes = "vec", tag = "2")] value: Vec<u8> }
    #[derive(Clone, PartialEq, prost::Message)] struct Asked { #[prost(message, optional, tag = "2")] message: Option<Any> }
    #[derive(Clone, PartialEq, prost::Message)] struct Status { #[prost(int32, tag = "1")] status: i32 }
    #[derive(Clone, PartialEq, prost::Message)] struct Said { #[prost(message, optional, tag = "2")] status: Option<Status>, #[prost(message, optional, tag = "3")] message: Option<Any> }
    fn asked(b: &[u8]) -> (String, Value) {
        let m = <Asked as prost::Message>::decode(b).unwrap().message.unwrap(); let ty = m.type_url.rsplit('/').next().unwrap().to_string();
        let v = proto::decode_message(&proto::builtin().message(&ty).unwrap(), &m.value).unwrap(); (ty.rsplit('.').next().unwrap().to_string(), v)
    }
    fn said(ty: &str, v: Value) -> Vec<u8> {
        let ty = format!("kiapi.common.commands.{ty}"); let value = proto::encode_message(&proto::builtin().message(&ty).unwrap(), &v).unwrap();
        prost::Message::encode_to_vec(&Said { status: Some(Status { status: 1 }), message: Some(Any { type_url: format!("type.googleapis.com/{ty}"), value }) })
    }

    #[test] fn only_real_item_ids_are_asked_for() {
        assert_eq!(ids(&json!(["00000000-0000-0000-0000-000000000000", "1b2c0f6e-0000-4a5b-8c9d-0123456789ab", "x", 3])), ["1b2c0f6e-0000-4a5b-8c9d-0123456789ab"]);
        assert!(ids(&Value::Null).is_empty());
    }

    /// A KiCad with `board` open that keeps what it was asked; `has`: the ids it still has.
    fn kicad(l: crate::plat::ipc::Listener, board: std::path::PathBuf, has: &'static [&'static str]) -> tokio::task::JoinHandle<Vec<(String, Value)>> {
        tokio::spawn(async move {
            let (mut s, _) = stand_in::accept(&l).await; let mut all = vec![];
            while let Some((id, b)) = stand_in::read_req(&mut s).await {
                let (ty, msg) = asked(&b);
                let answer = match ty.as_str() {
                    "GetOpenDocuments" => said("GetOpenDocumentsResponse", json!({"documents": [
                        {"type": "DOCTYPE_PCB", "board_filename": "other.kicad_pcb", "project": {"name": "other", "path": board.parent().unwrap().to_string_lossy()}},
                        {"type": "DOCTYPE_PCB", "board_filename": board.file_name().unwrap().to_string_lossy(), "project": {"name": "a", "path": board.parent().unwrap().to_string_lossy()}}]})),
                    "AddToSelection" => { let n = msg["items"].as_array().unwrap().iter().filter(|i| has.contains(&i["value"].as_str().unwrap())).count(); said("SelectionResponse", json!({"items": vec![proto::base64(b"x"); n]})) }
                    _ => said("RunActionResponse", json!({"status": "RAS_OK"})),
                };
                stand_in::write_rep(&mut s, id, &answer).await; all.push((ty, msg));
            }
            all
        })
    }

    #[tokio::test] async fn a_part_is_selected_in_the_persons_own_kicad() {
        let (place, l, dir) = stand_in::sock("own"); let pcb = dir.join("a.kicad_pcb"); std::fs::write(&pcb, TEN).unwrap();
        let srv = kicad(l, pcb.clone(), &["f-r1"]); let pcb = pcb.to_string_lossy().into_owned();
        let v = select_at(&[place], &pcb, Want { names: names(&["R1", "R9"], &[], &[]), sch: true, zoom: true, ..Default::default() }).await;
        assert_eq!((&v["kicad"], &v["found"]["references"], &v["not_found"]["references"]), (&json!(true), &json!(["R1"]), &json!(["R9"])));
        let asked = srv.await.unwrap();
        assert_eq!(asked.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["GetOpenDocuments", "ClearSelection", "AddToSelection", "RunAction", "RunAction"]);
        assert_eq!(asked[2].1["header"]["document"]["board_filename"], "a.kicad_pcb"); assert_eq!(asked[2].1["items"], json!([{"value": "f-r1"}]));
        assert_eq!(asked[3].1["action"], "common.Control.zoomFitSelection"); assert_eq!(asked[4].1["action"], "pcbnew.InteractiveSelection.SelectOnSchematic");
    }
    #[tokio::test] async fn an_item_gone_from_the_open_board_is_not_found_and_the_view_stays() {
        let (place, l, dir) = stand_in::sock("gone"); let pcb = dir.join("a.kicad_pcb"); std::fs::write(&pcb, TEN).unwrap();
        let srv = kicad(l, pcb.clone(), &[]);
        let v = select_at(&[place], &pcb.to_string_lossy(), Want { names: names(&["R1"], &[], &[]), zoom: true, ..Default::default() }).await;
        assert_eq!((&v["found"]["references"], &v["not_found"]["references"]), (&json!([]), &json!(["R1"])));
        assert_eq!(srv.await.unwrap().last().unwrap().0, "AddToSelection");
    }
    #[tokio::test] async fn a_kicad_that_refuses_is_said_and_is_no_failure() {
        let (place, l, dir) = stand_in::sock("busy"); let pcb = dir.join("a.kicad_pcb"); std::fs::write(&pcb, TEN).unwrap(); let folder = dir.to_string_lossy().into_owned();
        tokio::spawn(async move {
            let (mut s, _) = stand_in::accept(&l).await;
            while let Some((id, b)) = stand_in::read_req(&mut s).await {
                let docs = json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "a.kicad_pcb", "project": {"name": "a", "path": folder}}]});
                let r = if asked(&b).0 == "GetOpenDocuments" { said("GetOpenDocumentsResponse", docs) } else { prost::Message::encode_to_vec(&Said { status: Some(Status { status: 7 }), message: None }) };
                stand_in::write_rep(&mut s, id, &r).await;
            }
        });
        let v = select_at(&[place], &pcb.to_string_lossy(), Want { names: names(&["R1"], &[], &[]), ..Default::default() }).await;
        assert_eq!((&v["kicad"], &v["why"], &v["not_found"]["references"]), (&json!(true), &json!("KiCad is busy: a dialog is open"), &json!(["R1"])));
    }
    #[tokio::test] async fn a_kicad_with_another_board_is_left_alone() {
        let (place, l, dir) = stand_in::sock("another"); let pcb = dir.join("a.kicad_pcb"); std::fs::write(&pcb, TEN).unwrap();
        let mine = dir.join("mine.kicad_pcb"); std::fs::write(&mine, TEN).unwrap();
        let srv = kicad(l, pcb, &["f-r1"]);
        let v = select_at(&[place], &mine.to_string_lossy(), Want { ids: vec!["f-r1".into()], ..Default::default() }).await;
        assert_eq!(v, json!({"kicad": false}), "its API answers, so there is nothing to turn on"); assert_eq!(srv.await.unwrap().len(), 1);
        assert_eq!(select_at(&[], &mine.to_string_lossy(), Want::default()).await, json!({"kicad": false}), "no KiCad at all");
    }
    #[tokio::test] async fn a_silent_kicad_has_its_api_on() {
        let (place, l, _dir) = stand_in::sock("silent");
        let srv = tokio::spawn(async move { let (mut s, _) = stand_in::accept(&l).await; stand_in::read_req(&mut s).await; std::future::pending::<()>().await });
        let (open, on) = find(&[place], "a.kicad_pcb").await; srv.abort();
        assert!(open.is_none() && on);
        assert!(!find(&[], "a.kicad_pcb").await.1);
    }
}
