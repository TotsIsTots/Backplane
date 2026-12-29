//! Backplane's KiCad saves in a file format of its own, newer than any released KiCad's: one save writes the board and every sheet in it, and the
//! KiCad 9 or 10 the person also has then refuses to open the project. So a project whose files such a KiCad can still open is not opened in the editor,
//! nor changed by an agent or the BOM, until the person has said yes to that, once per project. Without another KiCad on this machine nothing is asked.
use super::ipc::Env;
use crate::hub::Hub;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The newest formats a released KiCad writes (10.0): a file past these is Backplane's KiCad's already.
const BOARD: u64 = 20260206;
const SCHEMATIC: u64 = 20260306;

/// Whether a KiCad that was released can still open the file at `path`, from its head alone; false for one that is not there or says no version.
fn released(path: &str) -> bool {
    use std::io::Read;
    let mut head = vec![];
    if std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut head)).is_err() { return false }
    let newest = if path.ends_with(".kicad_pcb") { BOARD } else { SCHEMATIC };
    super::savegate::file_version(&String::from_utf8_lossy(&head)).is_some_and(|v| v <= newest)
}
/// The kept yes of the project, by its name as the disk has it: an agent may spell a folder in another letter case than the pane did.
fn said(home: &Path, pro: &str) -> PathBuf { home.join("kicad-newer").join(super::mgmt::digest(&super::canonical::exact_name(pro))) }
/// Whether `env` is Backplane's KiCad, which saves in the newer format.
fn converts(env: &Env) -> bool { env.version.contains("-bp.") && !super::blood::is_cli(Path::new(&env.cli)) }
/// This machine's KiCad that is not Backplane's (tests: a file `other-kicad` in the hub's home, never this machine's own).
fn other_kicad(home: &Path, env: &Env) -> Option<PathBuf> {
    if cfg!(test) { return Some(home.join("other-kicad")).filter(|f| f.is_file()) }
    super::ipc::candidates(&super::ipc::places(home, None)).into_iter().find(|c| c.is_file() && !super::blood::is_cli(c) && !crate::review::stockdrc::ours(c, &env.cli))
}
/// The KiCad "Open the KiCad app" starts on `file`: the other one while the person has not said yes for its project (the pane offers it right after
/// Cancel, and nobody asks in KiCad's own window), else `env`.
pub fn app(home: &Path, env: Env, file: &str) -> Env {
    // (a board alone, or a sheet in a folder of its own, has no project there: asked about by its own name)
    let pro = Some(super::ipc::pro_of(file)).filter(|p| !p.is_empty()).unwrap_or_else(|| beside(file, "kicad_pro"));
    if file.is_empty() || !asks(home, &env, &pro) { return env }
    other_kicad(home, &env).map_or(env, |c| super::ipc::read_runtime(&c))
}
/// `app` for the hub's own KiCad: what a press of "Open in KiCad" starts on `file`, a far project's copy here too.
pub async fn app_for(hub: &Arc<Hub>, file: &str) -> Result<Env, String> {
    let (home, env, file) = (hub.cfg.home.clone(), super::ipc::runtime(hub).await, file.to_string());
    tokio::task::spawn_blocking(move || app(&home, env, &file)).await.map_err(|e| e.to_string())
}
/// Whether the person is to be asked before `pro` is opened to edit in, or changed through, the KiCad `env`.
pub fn asks(home: &Path, env: &Env, pro: &str) -> bool {
    if pro.is_empty() || !converts(env) || said(home, pro).is_file() || other_kicad(home, env).is_none() { return false }
    let files = super::project::read(&Path::new(pro).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default());
    let (pcb, sch) = if files.pro == pro { (files.pcb, files.sch) } else { (beside(pro, "kicad_pcb"), beside(pro, "kicad_sch")) };
    released(&pcb) || released(&sch)
}
fn beside(pro: &str, ext: &str) -> String { Path::new(pro).with_extension(ext).to_string_lossy().into_owned() }
/// The person said yes for `pro`.
pub fn agree(home: &Path, pro: &str) {
    let f = said(home, pro);
    if let Err(e) = std::fs::create_dir_all(f.parent().unwrap_or(home)).and_then(|_| std::fs::write(&f, b"")) { eprintln!("kicad: the yes to the newer file format is not kept for {pro}: {e}") }
}

/// Whether a request changes a board, a schematic or what the project says of them, or saves one: what is refused until the person has said yes. A change
/// KiCad only holds in memory counts (a title block, a net class): the next save would write it. `path`: the document the request is about.
fn changes(short: &str, msg: &serde_json::Value, path: &str) -> bool {
    // what is looked at, not what is in the file (the library tables are no design file either)
    const VIEW: &[&str] = &["SetVisibleLayers", "SetActiveLayer", "SetBoardEditorAppearanceSettings", "SetAgentActivity", "SetFoldPreview", "SetViewerConstructionState",
        "SetConstructionLayerState", "SetTheme", "SetChrome", "SetReservedKeys", "SetHostGeometry", "SetHostMarkers", "AddToSelection"];
    const VERBS: &[&str] = &["Set", "Add", "Update", "Create", "Delete", "Rename", "Copy", "Edit", "Move", "InteractiveMove", "Flip", "Place", "Import", "ParseAndCreate", "Replicate",
        "Optimize", "Apply", "Assign", "Sync", "SketchRoute", "RoutePlan"];
    match short {
        "BeginCommit" | "RefillZones" | "StartRefillZonesTask" | "SaveFootprintToLibrary" | "SaveLibraryItems" => true,
        "SaveDocument" => super::savegate::saves_design(msg, path),
        // a copy is a file of its own, unless it goes over one the other KiCad opens
        "SaveDocumentAs" | "SaveCopyOfDocument" => released(&Path::new(path).parent().unwrap_or(Path::new("")).join(msg["path"].as_str().unwrap_or("")).to_string_lossy()),
        _ => !VIEW.contains(&short) && !short.ends_with("LibraryTableEntry") && VERBS.iter().any(|v| short.starts_with(v)),
    }
}
/// Why a change to `pro` through the hub's KiCad is refused; None to go on.
pub async fn refused(hub: &Arc<Hub>, pro: &str, short: &str, msg: &serde_json::Value, path: &str) -> Option<String> {
    if !changes(short, msg, path) { return None }
    let env = super::ipc::runtime(hub).await;
    let (home, p) = (hub.cfg.home.clone(), pro.to_string());
    tokio::task::spawn_blocking(move || asks(&home, &env, &p)).await.unwrap_or(false).then(|| REFUSED.to_string())
}
const REFUSED: &str = "Nothing was changed: a save would put this project's files into Backplane KiCad's newer format, and the other KiCad on this computer could no longer open them. Only the person can agree to that: they open the project in Backplane's KiCad editor and press Open there, once per project. Then try again";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn project(dir: &Path, board: u64, sch: u64) -> String {
        std::fs::write(dir.join("a.kicad_pro"), "{}").unwrap();
        std::fs::write(dir.join("a.kicad_pcb"), format!("(kicad_pcb (version {board}) (generator \"pcbnew\"))")).unwrap();
        std::fs::write(dir.join("a.kicad_sch"), format!("(kicad_sch\n\t(version {sch})\n)")).unwrap();
        dir.join("a.kicad_pro").to_string_lossy().into_owned()
    }
    #[test] fn a_project_another_kicad_still_opens_is_asked_about_once() {
        let (home, dir) = (crate::plat::tmp::dir("newer-home"), crate::plat::tmp::dir("newer-p"));
        let ours = Env { version: "10.99.0-bp.17.3".into(), cli: "/k/bin/kicad-cli".into(), ..Default::default() };
        let pro = project(&dir, BOARD, SCHEMATIC);
        assert!(!asks(&home, &ours, &pro), "no other KiCad here");
        std::fs::write(home.join("other-kicad"), "").unwrap();
        assert!(asks(&home, &ours, &pro));
        assert!(!asks(&home, &Env { version: "10.0.6".into(), ..ours.clone() }, &pro), "a released KiCad saves in its own format");
        project(&dir, 20261031, SCHEMATIC); assert!(asks(&home, &ours, &pro), "the schematic is still to be converted");
        project(&dir, 20261031, 20261130); assert!(!asks(&home, &ours, &pro), "already in the newer format");
        project(&dir, 20241229, 20250114); assert!(asks(&home, &ours, &pro), "KiCad 9's");
        std::fs::remove_file(dir.join("a.kicad_sch")).unwrap(); assert!(asks(&home, &ours, &pro), "a board alone");
        let pcb = dir.join("a.kicad_pcb").to_string_lossy().into_owned();
        assert_eq!(app(&home, ours.clone(), &pcb).cli, home.join("other-kicad").to_string_lossy(), "the app is the person's own KiCad until then");
        agree(&home, &pro); assert!(!asks(&home, &ours, &pro), "asked once"); if cfg!(windows) { assert!(!asks(&home, &ours, &pro.to_uppercase().replace(".KICAD_PRO", ".kicad_pro")), "however it is spelled"); } assert_eq!(app(&home, ours.clone(), &pcb).cli, ours.cli);
        std::fs::remove_file(dir.join("a.kicad_pcb")).unwrap(); assert!(!asks(&home, &ours, ""));
        let alone = dir.join("sheets").join("b.kicad_sch"); std::fs::create_dir_all(alone.parent().unwrap()).unwrap(); std::fs::write(&alone, format!("(kicad_sch (version {SCHEMATIC}))")).unwrap();
        assert_ne!(app(&home, ours.clone(), &alone.to_string_lossy()).cli, ours.cli, "a sheet with no project beside it"); assert_eq!(app(&home, ours.clone(), "").cli, ours.cli);
    }
    /// Every change an agent, the BOM or a plan sends goes through the one place this is asked (`ipc::run_scoped`).
    #[tokio::test] async fn a_change_is_refused_before_kicad_is_started_and_a_read_is_not() {
        let (home, dir) = (crate::plat::tmp::dir("newer-hub"), crate::plat::tmp::dir("newer-hp"));
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.0.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let pro = project(&dir, BOARD, SCHEMATIC); std::fs::write(home.join("other-kicad"), "").unwrap();
        // a runtime of Backplane's, by its manifest
        let rt = home.join("rt"); std::fs::create_dir_all(rt.join("bin")).unwrap();
        std::fs::write(rt.join("manifest.json"), r#"{"version": "10.99.0-bp.17.3", "apiVersion": 1}"#).unwrap();
        let cli = rt.join("bin").join("kicad-cli"); std::fs::write(&cli, "").unwrap();
        hub.commit(&json!({"$":"SettingSet","key":"kicad.path","value":cli.to_string_lossy(),"at":1})).await.unwrap();
        let pcb = dir.join("a.kicad_pcb").to_string_lossy().into_owned();
        assert_eq!(refused(&hub, &pro, "BeginCommit", &json!({}), &pcb).await.as_deref(), Some(REFUSED));
        assert_eq!(refused(&hub, &pro, "GetItems", &json!({}), &pcb).await, None);
        assert_eq!(super::super::ipc::kicad_ipc_headless(&hub, &pcb, "kiapi.common.commands.BeginCommit", json!({})).await.unwrap_err(), REFUSED);
        agree(&home, &pro);
        assert_eq!(refused(&hub, &pro, "BeginCommit", &json!({}), &pcb).await, None);
    }
    #[test] fn reading_checking_and_simulating_are_never_refused() {
        for s in ["BeginCommit", "RefillZones", "SetTitleBlockInfo", "SetPageSettings", "SetNetClasses", "AddVariant", "ParseAndCreateItemsFromString", "OptimizeTracks", "SaveFootprintToLibrary"].iter().chain(super::super::ipc::ITEM_WRITES) { assert!(changes(s, &json!({}), "/p/a.kicad_pcb"), "{s}"); }
        assert!(changes("SaveDocument", &json!({"document": {"type": "DOCTYPE_SCHEMATIC"}}), "/p/a.kicad_sch") && !changes("SaveDocument", &json!({"document": {"type": "DOCTYPE_SYMBOL"}}), "/p/a.kicad_sym"));
        for s in ["GetItems", "OpenDocument", "RunDrc", "RunErc", "RunSimulation", "SaveCopyOfDocument", "Ping", "SaveDocumentToString", "StartDrcTask", "AddToSelection", "SetVisibleLayers", "AddLibraryTableEntry"] { assert!(!changes(s, &json!({}), "/p/a.kicad_pcb"), "{s}"); }
        let dir = crate::plat::tmp::dir("newer-copy"); project(&dir, BOARD, SCHEMATIC); let pcb = dir.join("a.kicad_pcb").to_string_lossy().into_owned();
        assert!(changes("SaveCopyOfDocument", &json!({"path": pcb}), &pcb) && changes("SaveDocumentAs", &json!({"path": "a.kicad_pcb"}), &pcb), "over the board itself");
        assert!(!changes("SaveCopyOfDocument", &json!({"path": "copy.kicad_pcb"}), &pcb));
    }
}
