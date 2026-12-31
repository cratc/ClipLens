use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::clipboard;
use crate::diag;
use crate::state::*;

pub enum HookEvent {
    LeftDown(POINT),
    LeftUp(POINT),
    Move(POINT),
    Key(u32),
}

static TX: OnceLock<Sender<HookEvent>> = OnceLock::new();
static CAP_TX: OnceLock<Sender<POINT>> = OnceLock::new();

const LLKHF_INJECTED: u32 = 0x10;

const MODIFIER_VKS: [u16; 8] = [
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];

/// Screen-capture / screenshot / annotation tools whose primary gesture is a
/// left-button drag over a full-screen overlay (selecting a screen region, not text).
/// ClipLens must never react to those drags: touching the clipboard or injecting
/// Ctrl+C while such a tool is finishing races with its own clipboard write and can
/// knock the screenshot out of the clipboard (or close its annotation UI early).
const SCREENSHOT_TOOL_EXES: &[&str] = &[
    "pixpin.exe",
    "snipaste.exe",
    "sharex.exe",
    "greenshot.exe",
    "fscapture.exe",
    "picpick.exe",
    "lightshot.exe",
    "flameshot.exe",
    "snagitcapture.exe",
    "snagit32.exe",
    "snippingtool.exe",
    "screenclippinghost.exe",
    "screensketch.exe",
];

fn is_screenshot_tool(exe: &str) -> bool {
    SCREENSHOT_TOOL_EXES
        .iter()
        .any(|t| t.eq_ignore_ascii_case(exe))
}

fn rect_covers(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
}

/// Heuristic for screen-capture overlays hosted inside general apps (WeChat / QQ /
/// Feishu screenshot, etc.) that cannot be skipped by process name: the foreground
/// window is topmost, has no caption and covers its whole monitor. Dragging there
/// selects a screen region, never text, so leave the clipboard/keys alone.
fn is_capture_overlay(fg_hwnd: isize) -> bool {
    if fg_hwnd == 0 {
        return false;
    }
    unsafe {
        let hwnd = fg_hwnd as HWND;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOPMOST == 0 {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        rect_covers(&wr, &mi.rcMonitor)
    }
}

/// If a modifier reports down via `GetAsyncKeyState` yet the hook has not seen a
/// key-down event for it within this window, treat it as stuck (remote-control
/// tools frequently drop a Shift/Ctrl key-up).
const STUCK_MODIFIER_MS: u64 = 2000;

static MOD_LAST_DOWN_MS: [AtomicU64; 8] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

fn should_ignore_key(flags: u32, extra_info: usize) -> bool {
    (flags & LLKHF_INJECTED) != 0 && extra_info == clipboard::SELF_INPUT_TAG
}

fn record_modifier_down(vk: u32, now_ms: u64) {
    let ts = now_ms.max(1);
    match vk as u16 {
        VK_LSHIFT => MOD_LAST_DOWN_MS[0].store(ts, Ordering::Relaxed),
        VK_RSHIFT => MOD_LAST_DOWN_MS[1].store(ts, Ordering::Relaxed),
        VK_SHIFT => {
            MOD_LAST_DOWN_MS[0].store(ts, Ordering::Relaxed);
            MOD_LAST_DOWN_MS[1].store(ts, Ordering::Relaxed);
        }
        VK_LCONTROL => MOD_LAST_DOWN_MS[2].store(ts, Ordering::Relaxed),
        VK_RCONTROL => MOD_LAST_DOWN_MS[3].store(ts, Ordering::Relaxed),
        VK_CONTROL => {
            MOD_LAST_DOWN_MS[2].store(ts, Ordering::Relaxed);
            MOD_LAST_DOWN_MS[3].store(ts, Ordering::Relaxed);
        }
        VK_LMENU => MOD_LAST_DOWN_MS[4].store(ts, Ordering::Relaxed),
        VK_RMENU => MOD_LAST_DOWN_MS[5].store(ts, Ordering::Relaxed),
        VK_MENU => {
            MOD_LAST_DOWN_MS[4].store(ts, Ordering::Relaxed);
            MOD_LAST_DOWN_MS[5].store(ts, Ordering::Relaxed);
        }
        VK_LWIN => MOD_LAST_DOWN_MS[6].store(ts, Ordering::Relaxed),
        VK_RWIN => MOD_LAST_DOWN_MS[7].store(ts, Ordering::Relaxed),
        _ => {}
    }
}

fn is_modifier_stuck(last_down_ms: u64, now_ms: u64) -> bool {
    last_down_ms == 0 || now_ms.saturating_sub(last_down_ms) >= STUCK_MODIFIER_MS
}

// Accept both physical and injected mouse events so remote-control tools
// (e.g. RustDesk, StarDesk, RDP) and touch/pen input trigger text selection normally.
// ClipLens itself never injects mouse events, so there is no self-trigger loop.
unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(l as *const MSLLHOOKSTRUCT);
        if let Some(tx) = TX.get() {
            match w as u32 {
                WM_LBUTTONDOWN => { let _ = tx.send(HookEvent::LeftDown(info.pt)); }
                WM_LBUTTONUP => { let _ = tx.send(HookEvent::LeftUp(info.pt)); }
                WM_MOUSEMOVE => {
                    if TOOLBAR_VISIBLE.load(Ordering::Relaxed) || BUBBLE_VISIBLE.load(Ordering::Relaxed) {
                        let _ = tx.send(HookEvent::Move(info.pt));
                    }
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && (w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN) {
        let info = &*(l as *const KBDLLHOOKSTRUCT);
        if !should_ignore_key(info.flags, info.dwExtraInfo) {
            record_modifier_down(info.vkCode, GetTickCount64());
            if TOOLBAR_VISIBLE.load(Ordering::Relaxed) || BUBBLE_VISIBLE.load(Ordering::Relaxed) {
                if let Some(tx) = TX.get() {
                    let _ = tx.send(HookEvent::Key(info.vkCode));
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

pub fn start() {
    let (tx, rx) = channel::<HookEvent>();
    let _ = TX.set(tx);
    let (ctx, crx) = channel::<POINT>();
    let _ = CAP_TX.set(ctx);
    std::thread::spawn(hook_thread);
    std::thread::spawn(move || worker(rx));
    std::thread::spawn(move || capture_worker(crx));
}

fn hook_thread() {
    unsafe {
        let hmod = GetModuleHandleW(std::ptr::null());
        let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
        let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), hmod, 0);
        if mh.is_null() || kh.is_null() {
            diag::log("hook install FAILED");
            eprintln!("failed to install global hooks");
            return;
        }
        diag::log("hook installed");
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(mh);
        UnhookWindowsHookEx(kh);
    }
}

fn dist(a: POINT, b: POINT) -> f64 {
    let dx = (a.x - b.x) as f64;
    let dy = (a.y - b.y) as f64;
    (dx * dx + dy * dy).sqrt()
}

pub fn hide_toolbar() {
    if let Some(w) = app().get_webview_window("toolbar") {
        crate::win::hide_win32(&w);
    }
    TOOLBAR_VISIBLE.store(false, Ordering::Relaxed);
}

pub fn hide_bubble() {
    if let Some(w) = app().get_webview_window("bubble") {
        crate::win::hide_win32(&w);
    }
    BUBBLE_VISIBLE.store(false, Ordering::Relaxed);
    BUBBLE_PINNED.store(false, Ordering::Relaxed);
}

fn worker(rx: std::sync::mpsc::Receiver<HookEvent>) {
    let mut down: Option<(POINT, Instant)> = None;
    let mut last_up: Option<(POINT, Instant)> = None;
    for ev in rx {
        match ev {
            HookEvent::LeftDown(p) => {
                down = Some((p, Instant::now()));
                let g = *GEOM.lock().unwrap();
                if TOOLBAR_VISIBLE.load(Ordering::Relaxed) && !rect_contains(&g.toolbar, p.x, p.y) {
                    hide_toolbar();
                }
                if BUBBLE_VISIBLE.load(Ordering::Relaxed)
                    && !BUBBLE_PINNED.load(Ordering::Relaxed)
                    && !rect_contains(&g.bubble, p.x, p.y)
                {
                    hide_bubble();
                }
            }
            HookEvent::LeftUp(p) => {
                let drag_px = down.map(|(d, _)| dist(d, p)).unwrap_or(0.0);
                let is_drag = drag_px >= 6.0;
                // Use the system double-click time (user setting), clamped for sanity.
                let dbl_ms = {
                    let t = unsafe { GetDoubleClickTime() } as u64;
                    if t == 0 { 500 } else { t.min(900) }
                };
                let is_dbl = last_up
                    .map(|(lp, lt)| lt.elapsed() < Duration::from_millis(dbl_ms) && dist(lp, p) < 8.0)
                    .unwrap_or(false);
                down = None;
                let tb_vis = TOOLBAR_VISIBLE.load(Ordering::Relaxed);
                let bb_vis = BUBBLE_VISIBLE.load(Ordering::Relaxed);
                let g = *GEOM.lock().unwrap();
                // Only treat a click as "inside our UI" when that UI is actually visible;
                // otherwise the stale rect from a previously hidden toolbar suppresses
                // the next selections in the same area.
                let in_ours = (tb_vis && rect_contains(&g.toolbar, p.x, p.y))
                    || (bb_vis && rect_contains(&g.bubble, p.x, p.y))
                    || point_on_own_window(p);
                last_up = Some((p, Instant::now()));
                if !in_ours && (is_drag || is_dbl) {
                    diag::log(format!(
                        "trigger drag={} dbl={} drag_px={:.1} at ({},{}) toolbar_visible={} bubble_visible={}",
                        is_drag, is_dbl, drag_px, p.x, p.y, tb_vis, bb_vis
                    ));
                    GEOM.lock().unwrap().anchor = p;
                    if let Some(tx) = CAP_TX.get() {
                        let _ = tx.send(p);
                    }
                } else if in_ours && (is_drag || is_dbl) {
                    diag::log(format!(
                        "suppressed-own-rect at ({},{}) toolbar_visible={} bubble_visible={}",
                        p.x, p.y, tb_vis, bb_vis
                    ));
                }
            }
            HookEvent::Move(p) => {
                let hide_dist = state().config.lock().unwrap().settings.hide_distance as i32;
                let g = *GEOM.lock().unwrap();
                if TOOLBAR_VISIBLE.load(Ordering::Relaxed) && rect_dist(&g.toolbar, p.x, p.y) > hide_dist {
                    hide_toolbar();
                } else if BUBBLE_VISIBLE.load(Ordering::Relaxed)
                    && !BUBBLE_PINNED.load(Ordering::Relaxed)
                    && rect_dist(&g.bubble, p.x, p.y) > hide_dist
                {
                    hide_bubble();
                }
            }
            HookEvent::Key(vk) => {
                if vk == VK_ESCAPE as u32 {
                    hide_toolbar();
                    if !BUBBLE_PINNED.load(Ordering::Relaxed) {
                        hide_bubble();
                    }
                } else if vk != VK_CONTROL as u32
                    && vk != VK_SHIFT as u32
                    && vk != VK_MENU as u32
                    && vk != VK_LWIN as u32
                    && vk != VK_RWIN as u32
                {
                    hide_toolbar();
                }
            }
        }
    }
}

/// Mouse interaction inside any of our own windows (memo / settings / AI / toolbar) must not
/// trigger external text capture or simulated Ctrl+C (which interrupts window dragging).
fn point_on_own_window(p: POINT) -> bool {
    unsafe {
        let hwnd = WindowFromPoint(p);
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == std::process::id()
    }
}

fn modifier_slot(vk: u16) -> Option<usize> {
    MODIFIER_VKS.iter().position(|&m| m == vk)
}

/// Return modifier keys currently reported as down by Windows.
fn down_modifiers() -> Vec<u16> {
    let mut out = Vec::new();
    unsafe {
        for &vk in &MODIFIER_VKS {
            if (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 {
                out.push(vk);
            }
        }
        // Fallback when only the non-sided virtual key reports down.
        if !out.iter().any(|&v| v == VK_LSHIFT || v == VK_RSHIFT)
            && (GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0
        {
            out.push(VK_SHIFT);
        }
        if !out.iter().any(|&v| v == VK_LCONTROL || v == VK_RCONTROL)
            && (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0
        {
            out.push(VK_CONTROL);
        }
        if !out.iter().any(|&v| v == VK_LMENU || v == VK_RMENU)
            && (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0
        {
            out.push(VK_MENU);
        }
    }
    out
}

fn all_modifiers_stuck_with(vks: &[u16], last_downs: &[u64; 8], now_ms: u64) -> bool {
    !vks.is_empty()
        && vks.iter().all(|&vk| match vk {
            VK_SHIFT => {
                is_modifier_stuck(last_downs[0], now_ms)
                    && is_modifier_stuck(last_downs[1], now_ms)
            }
            VK_CONTROL => {
                is_modifier_stuck(last_downs[2], now_ms)
                    && is_modifier_stuck(last_downs[3], now_ms)
            }
            VK_MENU => {
                is_modifier_stuck(last_downs[4], now_ms)
                    && is_modifier_stuck(last_downs[5], now_ms)
            }
            other => modifier_slot(other)
                .map(|i| is_modifier_stuck(last_downs[i], now_ms))
                .unwrap_or(false),
        })
}

fn all_modifiers_stuck(vks: &[u16], now_ms: u64) -> bool {
    let last_downs: [u64; 8] = std::array::from_fn(|i| MOD_LAST_DOWN_MS[i].load(Ordering::Relaxed));
    all_modifiers_stuck_with(vks, &last_downs, now_ms)
}

fn foreground_info() -> (isize, String) {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return (0, String::new());
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return (hwnd as isize, String::new());
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return (hwnd as isize, String::new());
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        (hwnd as isize, path.rsplit('\\').next().unwrap_or("").to_lowercase())
    }
}

fn capture_via_clipboard(exe: &str) -> Option<String> {
    let seq0 = clipboard::seq();
    let snap = match clipboard::snapshot() {
        Ok(s) => s,
        Err(e) => {
            diag::log(format!("capture skip: clipboard snapshot failed: {e} ({exe})"));
            return None;
        }
    };
    if !snap.skipped.is_empty() {
        diag::log(format!(
            "capture note: skipped clipboard formats {:?} ({exe})",
            snap.skipped
        ));
    }
    // Let physically held modifiers (Shift/Alt/Win/Ctrl) go up first so our
    // simulated Ctrl+C is not turned into Ctrl+Shift+C / Ctrl+Alt+C etc.
    let mut held = down_modifiers();
    for _ in 0..30 {
        if held.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        held = down_modifiers();
    }
    if !held.is_empty() {
        let now_ms = unsafe { GetTickCount64() };
        if all_modifiers_stuck(&held, now_ms) {
            diag::log(format!("capture note: releasing stuck modifiers {:?} ({exe})", held));
            clipboard::release_modifiers(&held);
            std::thread::sleep(Duration::from_millis(15));
            held = down_modifiers();
        }
        if !held.is_empty() {
            diag::log(format!("capture skip: modifier keys still held {:?} ({exe})", held));
            return None;
        }
    }
    let sent = clipboard::send_ctrl_c();
    if sent != 4 {
        diag::log(format!("capture warn: SendInput returned {sent} ({exe})"));
    }

    let mut changed = false;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(10));
        if clipboard::seq() != seq0 {
            changed = true;
            break;
        }
    }
    if !changed {
        diag::log(format!("capture skip: clipboard unchanged after 1000ms ({exe})"));
        return None;
    }
    // The clipboard changed after our Ctrl+C. Only a text payload with no picture
    // data can be the result of our own simulated copy: if another program (e.g.
    // a screenshot tool) wrote an image in the same time window, restoring the old
    // snapshot would wipe that new content, so keep it instead.
    let text = match clipboard::read_text() {
        Some(t) => t,
        None => {
            diag::log(format!(
                "capture skip: clipboard now holds non-text data, keeping it ({exe})"
            ));
            return None;
        }
    };
    let keep_new_image = clipboard::has_image();
    let seq1 = clipboard::seq();
    std::thread::sleep(Duration::from_millis(30));
    // Only restore if nobody else touched the clipboard in between.
    if keep_new_image {
        diag::log(format!(
            "capture note: new clipboard holds image data, snapshot not restored ({exe})"
        ));
    } else if clipboard::seq() == seq1 {
        clipboard::restore(&snap);
    }
    if text.trim().is_empty() {
        diag::log(format!("capture skip: empty text ({exe})"));
        return None;
    }
    Some(text)
}

fn capture_worker(rx: std::sync::mpsc::Receiver<POINT>) {
    let own_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let uia = crate::uia::UiaSession::new();
    while rx.recv().is_ok() {
        // Debounce: drain any burst of queued selection events.
        while rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(90));

        let (fg_hwnd, exe) = foreground_info();
        if exe.is_empty() || exe == own_exe {
            diag::log(format!("capture skip: foreground exe empty/own ({exe})"));
            continue;
        }
        if is_screenshot_tool(&exe) {
            diag::log(format!("capture skip: screenshot tool ({exe})"));
            continue;
        }
        if is_capture_overlay(fg_hwnd) {
            diag::log(format!("capture skip: capture overlay window ({exe})"));
            continue;
        }
        let cfg = state().config.lock().unwrap().clone();
        if cfg.settings.blacklist.iter().any(|b| b.eq_ignore_ascii_case(&exe)) {
            diag::log(format!("capture skip: blacklisted ({exe})"));
            continue;
        }

        let t0 = Instant::now();
        // 1. UI Automation primary path: zero clipboard touch, fast & Win+V clean.
        // 2. Fallback to simulated Ctrl+C for apps that do not expose TextPattern.
        let (text, method) = if let Some(t) = uia.try_read_selection() {
            (t, "uia")
        } else if let Some(t) = capture_via_clipboard(&exe) {
            (t, "ctrl-c")
        } else {
            continue;
        };
        let page_url = uia.try_read_browser_url(fg_hwnd, &exe).unwrap_or_default();
        diag::log(format!(
            "capture ok ({method}): {} chars in {}ms ({exe})",
            text.chars().count(),
            t0.elapsed().as_millis()
        ));
        *state().pending_text.lock().unwrap() = Some(text.clone());
        *state().pending_app.lock().unwrap() = exe.clone();
        *state().pending_url.lock().unwrap() = page_url.clone();
        *state().pending_hwnd.lock().unwrap() = fg_hwnd;
        let mut actions: Vec<serde_json::Value> = cfg.actions.iter()
            .filter(|a| a.enabled)
            .map(|a| {
                let mut v = serde_json::to_value(a).unwrap_or_default();
                if a.kind == "builtin" && a.builtin == "speak" && crate::tts::is_speaking() {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("icon".into(), serde_json::Value::String("svg:volume-stop".into()));
                        obj.insert("name".into(), serde_json::Value::String("停止朗读".into()));
                    }
                }
                v
            })
            .collect();
        actions.extend(crate::ext::toolbar_items(&text, &exe, &page_url));
        let st = &cfg.settings;
        let payload = serde_json::json!({
            "text": text,
            "actions": actions,
            "writingActions": Vec::<serde_json::Value>::new(),
            "maxWidth": crate::win::toolbar_max_width(),
            "mode": st.toolbar_mode,
            "iconSize": st.toolbar_icon_size,
            "opacity": st.toolbar_opacity,
            "maxActions": st.max_actions,
        });
        *state().pending_toolbar.lock().unwrap() = Some(payload.clone());
        if let Err(e) = app().emit_to("toolbar", "selection", payload) {
            diag::log(format!("emit selection failed: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_filter_ignores_only_self_injected_keys() {
        assert!(!should_ignore_key(0, 0));
        assert!(!should_ignore_key(0, clipboard::SELF_INPUT_TAG));
        assert!(!should_ignore_key(LLKHF_INJECTED, 0));
        assert!(!should_ignore_key(LLKHF_INJECTED | 0x02, 0x1234));
        assert!(should_ignore_key(LLKHF_INJECTED, clipboard::SELF_INPUT_TAG));
        assert!(should_ignore_key(LLKHF_INJECTED | 0x02, clipboard::SELF_INPUT_TAG));
    }

    #[test]
    fn screenshot_tools_are_skipped_by_builtin_name_list() {
        assert!(is_screenshot_tool("pixpin.exe"));
        assert!(is_screenshot_tool("PixPin.EXE"));
        assert!(is_screenshot_tool("snipaste.exe"));
        assert!(is_screenshot_tool("snippingtool.exe"));
        // Normal apps that users do select text in must still be captured.
        assert!(!is_screenshot_tool("msedge.exe"));
        assert!(!is_screenshot_tool("wechat.exe"));
        assert!(!is_screenshot_tool("explorer.exe"));
        assert!(!is_screenshot_tool(""));
    }

    #[test]
    fn capture_overlay_rect_must_cover_the_whole_monitor() {
        let mon = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let exact = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let oversize = RECT { left: -100, top: -50, right: 2000, bottom: 1200 };
        let work_area = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let partial = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        assert!(rect_covers(&exact, &mon));
        assert!(rect_covers(&oversize, &mon));
        assert!(!rect_covers(&work_area, &mon));
        assert!(!rect_covers(&partial, &mon));
    }

    #[test]
    fn stuck_modifier_detection_distinguishes_fresh_and_stale_downs() {
        let never = [0u64; 8];
        // Stuck before ClipLens even started -> treated as stuck
        assert!(all_modifiers_stuck_with(&[VK_RSHIFT], &never, 500));
        assert!(!all_modifiers_stuck_with(&[], &never, 500));

        // Recently pressed (< STUCK_MODIFIER_MS ago) -> NOT stuck
        let mut fresh = [0u64; 8];
        fresh[1] = 10_000; // VK_RSHIFT
        assert!(!all_modifiers_stuck_with(&[VK_RSHIFT], &fresh, 11_000));
        assert!(!all_modifiers_stuck_with(&[VK_SHIFT], &fresh, 11_000));
        // Stale (>= STUCK_MODIFIER_MS ago) -> stuck
        assert!(all_modifiers_stuck_with(&[VK_RSHIFT], &fresh, 12_500));
        assert!(all_modifiers_stuck_with(&[VK_SHIFT], &fresh, 12_500));

        // Mixed: one stale, one fresh -> must NOT release
        fresh[2] = 12_000; // VK_LCONTROL freshly pressed
        assert!(!all_modifiers_stuck_with(&[VK_RSHIFT, VK_LCONTROL], &fresh, 12_500));
    }
}
