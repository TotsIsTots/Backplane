//! The platform layer end to end: what a child process gets on this system.
/// A script handed to the shell reaches it byte for byte (quotes, backslashes, a drive path), and so do its arguments.
#[test] fn a_script_and_its_arguments_reach_the_shell_unchanged() {
    let script = r#"case "$1" in [a-zA-Z]:[\\/]*) printf 'drive|%s|%s' "$1" "$2";; *) printf 'other|%s' "$1";; esac"#;
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "sh").args(["-c", script, "sh", r"C:\Users\RUNNER~1\x y", r#"[\\/] "q" \"#]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), r#"drive|C:\Users\RUNNER~1\x y|[\\/] "q" \"#, "{}", String::from_utf8_lossy(&o.stderr));
}
/// Whose message box may be answered: one of a program under this hub, never a person's, nor one whose parent's pid was given away.
#[test] fn only_what_runs_under_the_hub_is_under_it() {
    let parent = |p: u32| match p { 10 => Some(1), 20 => Some(10), 30 => Some(20), 40 => Some(5), 50 => Some(10), 60 => Some(61), 61 => Some(60), 70 => Some(99), _ => None };
    let born = |p: u32| match p { 99 => None, 50 => Some(3), p => Some(p as u64) };
    let u = |p| crate::plat::under(p, 10, parent, born);
    assert!(u(20) && u(30), "its child and its child's child");
    assert!(!u(40) && !u(10) && !u(1), "another's, itself, its own parent");
    assert!(!u(50), "older than the hub: its parent was another process with that pid");
    assert!(!u(60) && !u(70), "a ring, a parent that is gone");
}
/// Windows: a program under us waits at a message box; one look answers it and says what it said. (The program: this test again, by its own name.)
#[cfg(windows)] #[test] fn a_message_box_of_a_program_we_run_is_answered() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK};
    const TEXT: &str = "Broken polygon, dropping path";
    if std::env::var_os("BP_TEST_BOX").is_some() {
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        unsafe { MessageBoxW(std::ptr::null_mut(), w(TEXT).as_ptr(), w("Message").as_ptr(), MB_OK) };
        return
    }
    let me = std::env::current_exe().unwrap(); let image = me.file_name().unwrap().to_string_lossy().into_owned();
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &me).args(["--exact", &format!("{}::a_message_box_of_a_program_we_run_is_answered", module_path!().split_once("::").unwrap().1)]).env("BP_TEST_BOX", "1").stdout(std::process::Stdio::null()).spawn().unwrap();
    let (mut said, mut told, t0) = (Default::default(), vec![], std::time::Instant::now());
    let ended = loop {
        assert!(crate::plat::hub::answer_pass("another.exe", &mut Default::default()).is_empty(), "only the program named");
        told.extend(crate::plat::hub::answer_pass(&image, &mut said));
        if let Some(s) = c.try_wait().unwrap() { break s }
        if t0.elapsed().as_secs() > 30 { let _ = c.kill(); let _ = c.wait(); panic!("still waiting for a click; answered: {told:?}") }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(ended.success() && told == [TEXT], "{ended:?} {told:?}");
}
