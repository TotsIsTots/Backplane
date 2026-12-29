//! Windows: Backplane's KiCad crashed whenever it closed with a Properties panel shown in any of its editors (0xc0000005 in wxmsw34u_core, SetToolTip;
//! bp.17.3). The panel's own children are deleted first, then Windows hides the panel as it is destroyed, and the panel's `onShow`
//! (KiCad's common/widgets/properties_panel.cpp) runs for a hide too and uses its deleted button. The schematic editor made ready behind the board
//! editor has that panel shown, unseen, so nearly every close met it. The cure belongs in KiCad (that handler off in the panel's destructor);
//! until then the panels' windows are hidden before the hub's Close, while all of KiCad is alive: a window already hidden gets no such message.
//! KiCad's settings keep the panel as the person had it (they are written from its layout, not from the window).

/// The name wxPropertyGrid gives its window: the Properties panel is its parent (KiCad's PROPERTIES_PANEL has no name of its own).
#[cfg(windows)]
const GRID: &str = "wxPropertyGrid";

/// Hides the Properties panels KiCad `pid` shows, in every editor of its; what was hidden, for `show` should KiCad not close.
#[cfg(windows)]
pub async fn hide(pid: u32) -> Vec<u64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_HIDE};
    let panels = shown(pid);
    for p in &panels { unsafe { ShowWindowAsync(*p as usize as _, SW_HIDE); } }
    // KiCad's own thread does it; one busy for longer has it in its queue before it deletes anything
    for _ in 0..20 { if !panels.iter().any(|p| visible(*p)) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await; }
    panels
}
#[cfg(windows)]
pub fn show(panels: &[u64]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOWNA};
    for p in panels { unsafe { ShowWindowAsync(*p as usize as _, SW_SHOWNA); } }
}
/// The window's own visible bit: what decides here, whether its editor is on screen or not.
#[cfg(windows)]
fn visible(w: u64) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_STYLE, WS_VISIBLE};
    unsafe { GetWindowLongPtrW(w as usize as _, GWL_STYLE) & WS_VISIBLE as isize != 0 }
}
/// Found by the process, wherever its holder is: in the app's window, or alone once the app has gone (the session's `holder` can be 0 then).
#[cfg(windows)]
fn shown(pid: u32) -> Vec<u64> {
    use windows_sys::Win32::{Foundation::{HWND, LPARAM}, UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, GetAncestor, GetWindowTextW, GetWindowThreadProcessId, GA_PARENT}};
    unsafe extern "system" fn top(w: HWND, out: LPARAM) -> windows_sys::core::BOOL { unsafe { EnumChildWindows(w, Some(each), out); } 1 }
    unsafe extern "system" fn each(w: HWND, out: LPARAM) -> windows_sys::core::BOOL {
        let (pid, found) = unsafe { &mut *(out as *mut (u32, Vec<u64>)) };
        let mut owner = 0; unsafe { GetWindowThreadProcessId(w, &mut owner); }
        if owner != *pid { return 1 }
        let mut name = [0u16; 32];
        let n = unsafe { GetWindowTextW(w, name.as_mut_ptr(), name.len() as i32) }.max(0) as usize;
        if String::from_utf16_lossy(&name[..n]) == GRID { found.push(unsafe { GetAncestor(w, GA_PARENT) } as usize as u64); }
        1
    }
    let mut all = (pid, Vec::<u64>::new());
    if pid != 0 { unsafe { EnumWindows(Some(top), &mut all as *mut (u32, Vec<u64>) as LPARAM); } }
    all.1.retain(|p| visible(*p));
    all.1
}
#[cfg(not(windows))]
pub async fn hide(_pid: u32) -> Vec<u64> { vec![] }
#[cfg(not(windows))]
pub fn show(_panels: &[u64]) {}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, PeekMessageW, MSG, PM_REMOVE, WS_CHILD, WS_POPUP, WS_VISIBLE};
    /// This thread's windows do what other threads asked of them only while it takes its messages, as KiCad's does.
    async fn take_messages() { for _ in 0..12 { unsafe { let mut m: MSG = std::mem::zeroed(); while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {} } tokio::time::sleep(std::time::Duration::from_millis(10)).await; } }
    #[tokio::test] async fn only_the_properties_panels_shown_in_this_kicad_are_hidden_and_come_back() {
        let w = |name: &str, style: u32, parent: u64| -> u64 {
            let z = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            unsafe { CreateWindowExW(0, z("STATIC").as_ptr(), z(name).as_ptr(), style, 0, 0, 10, 10, parent as usize as _, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) as usize as u64 }
        };
        let holder = w("", WS_POPUP, 0);
        // an editor never on screen: its panel's own bit counts
        let sch = w("Schematic Editor", WS_CHILD, holder); let panel = w("", WS_CHILD | WS_VISIBLE, sch); w(GRID, WS_CHILD | WS_VISIBLE, panel);
        let pcb = w("PCB Editor", WS_CHILD | WS_VISIBLE, holder); let closed = w("", WS_CHILD, pcb); w(GRID, WS_CHILD | WS_VISIBLE, closed);
        let layers = w("", WS_CHILD | WS_VISIBLE, pcb);
        let me = std::process::id();
        assert!(hide(0).await.is_empty() && hide(me + 1).await.is_empty() && visible(panel), "another program's windows are left alone");
        let (hidden, ()) = tokio::join!(hide(me), take_messages());
        assert_eq!(hidden, [panel]); assert!(!visible(panel) && visible(layers) && visible(pcb));
        show(&hidden); take_messages().await; assert!(visible(panel) && !visible(closed), "KiCad did not close: as it was");
        unsafe { DestroyWindow(holder as usize as _); }
    }
}
