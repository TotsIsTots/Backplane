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
/// The kept yes of the project.
fn said(home: &Path, pro: &str) -> PathBuf { home.join("kicad-newer").join(super::mgmt::digest(pro)) }
/// Whether `env` is Backplane's KiCad, which saves in the newer format.
fn converts(env: &Env) -> bool { env.version.contains("-bp.") && !super::blood::is_cli(Path::new(&env.cli)) }
/// Whether this machine has a KiCad that is not Backplane's (tests: a file `other-kicad` in the hub's home, never this machine's own).
fn other_kicad(home: &Path, env: &Env) -> bool {
    if cfg!(test) { return home.join("other-kicad").is_file() }
    super::ipc::candidates(&super::ipc::places(home, None)).iter().any(|c| c.is_file() && !super::blood::is_cli(c) && !crate::review::stockdrc::ours(c, &env.cli))
}
/// Whether the person is to be asked before `pro` is opened to edit in, or changed through, the KiCad `env`.
pub fn asks(home: &Path, env: &Env, pro: &str) -> bool {
    if pro.is_empty() || !converts(env) || said(home, pro).is_file() || !other_kicad(home, env) { return false }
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

/// Whether a request changes a board or schematic or saves one: what is refused until the person has said yes.
fn changes(short: &str, msg: &serde_json::Value, path: &str) -> bool {
    matches!(short, "BeginCommit" | "RefillZones") || super::ipc::ITEM_WRITES.contains(&short) || (short == "SaveDocument" && super::savegate::saves_design(msg, path))
}
/// Why a change to `pro` through the hub's KiCad is refused; None to go on.
pub async fn refused(hub: &Arc<Hub>, pro: &str, short: &str, msg: &serde_json::Value, path: &str) -> Option<String> {
    if !changes(short, msg, path) { return None }
    let env = super::ipc::runtime(hub).await;
    let (home, p) = (hub.cfg.home.clone(), pro.to_string());
    tokio::task::spawn_blocking(move || asks(&home, &env, &p)).await.unwrap_or(false).then(|| REFUSED.to_string())
}
const REFUSED: &str = "Nothing was changed: a save would put this project's files into Backplane KiCad's newer format, and the other KiCad on this computer could no longer open them. Only the person can agree to that: they open the project in Backplane's KiCad editor and press Open there, once per project. Then try again.";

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
        agree(&home, &pro); assert!(!asks(&home, &ours, &pro), "asked once");
        std::fs::remove_file(dir.join("a.kicad_pcb")).unwrap(); assert!(!asks(&home, &ours, ""));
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
        for s in ["BeginCommit", "CreateItems", "RefillZones"] { assert!(changes(s, &json!({}), "/p/a.kicad_pcb"), "{s}"); }
        assert!(changes("SaveDocument", &json!({"document": {"type": "DOCTYPE_SCHEMATIC"}}), "/p/a.kicad_sch") && !changes("SaveDocument", &json!({"document": {"type": "DOCTYPE_SYMBOL"}}), "/p/a.kicad_sym"));
        for s in ["GetItems", "OpenDocument", "RunDrc", "RunErc", "RunSimulation", "SaveCopyOfDocument", "Ping"] { assert!(!changes(s, &json!({}), "/p/a.kicad_pcb"), "{s}"); }
    }
}
