use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use windows_sys::Win32::Foundation::{CloseHandle, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::clipboard;
use crate::diag;
use crate::state::*;

/// Test-only hook: when env CLIPLENS_TEST_ACCEPT_INJECTED=1 is set on a debug build,
/// simulated (SendInput) mouse events are processed like real user input.
#[cfg(debug_assertions)]
fn accept_injected() -> bool {
    static ACCEPT: OnceLock<bool> = OnceLock::new();
    *ACCEPT.get_or_init(|| {
        std::env::var("CLIPLENS_TEST_ACCEPT_INJECTED")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}
#[cfg(not(debug_assertions))]
fn accept_injected() -> bool {
    false
}

pub enum HookEvent {
    LeftDown(POINT),
    LeftUp(POINT),
    Move(POINT),
    Key(u32),
}

static TX: OnceLock<Sender<HookEvent>> = OnceLock::new();
static CAP_TX: OnceLock<Sender<POINT>> = OnceLock::new();

const LLKHF_INJECTED: u32 = 0x10;
const LLMHF_INJECTED: u32 = 0x01;

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(l as *const MSLLHOOKSTRUCT);
        if info.flags & LLMHF_INJECTED == 0 || accept_injected() {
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
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && (w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN) {
        let info = &*(l as *const KBDLLHOOKSTRUCT);
        if info.flags & LLKHF_INJECTED == 0
            && (TOOLBAR_VISIBLE.load(Ordering::Relaxed) || BUBBLE_VISIBLE.load(Ordering::Relaxed))
        {
            if let Some(tx) = TX.get() {
                let _ = tx.send(HookEvent::Key(info.vkCode));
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

/// True while any modifier that would turn Ctrl+C into a different shortcut is physically down.
fn modifiers_down() -> bool {
    unsafe {
        [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_CONTROL]
            .iter()
            .any(|&vk| (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0)
    }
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
    let mut held = false;
    for _ in 0..30 {
        if !modifiers_down() {
            held = false;
            break;
        }
        held = true;
        std::thread::sleep(Duration::from_millis(10));
    }
    if held {
        diag::log(format!("capture skip: modifier keys still held ({exe})"));
        return None;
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
    let text = clipboard::read_text().unwrap_or_default();
    let seq1 = clipboard::seq();
    std::thread::sleep(Duration::from_millis(30));
    // Only restore if nobody else touched the clipboard in between.
    if clipboard::seq() == seq1 {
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
