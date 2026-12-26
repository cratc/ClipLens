use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::state::*;

pub fn scale_for_point(pt: POINT) -> f64 {
    unsafe {
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if !m.is_null() {
            let mut dpi_x: u32 = 0;
            let mut dpi_y: u32 = 0;
            if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_x > 0 {
                return dpi_x as f64 / 96.0;
            }
        }
        GetDpiForSystem() as f64 / 96.0
    }
}

pub fn scale() -> f64 {
    let anchor = GEOM.lock().unwrap().anchor;
    scale_for_point(anchor)
}

/// Make a window non-activating so the host app keeps focus and selection.
pub fn no_activate(w: &WebviewWindow) {
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            let h = hwnd.0 as _;
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE as isize | WS_EX_TOOLWINDOW as isize);
            SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// Hide a popup via Win32 SW_HIDE. Must pair with our Win32 show path:
/// Tauri `w.hide()` checks tao's cached VISIBLE flag (which raw Win32 SetWindowPos
/// bypasses), computes diff==empty and skips hiding altogether.
pub fn hide_win32(w: &WebviewWindow) {
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            ShowWindow(hwnd.0 as _, SW_HIDE);
        }
    }
}

/// Show an already-positioned window without activating it.
/// Never use Tauri `w.show()` for passive popups: tao drops MARKER_DONT_FOCUS
/// after creation and falls back to ShowWindow(SW_SHOW), stealing foreground
/// focus from browsers (which dismisses Edge's native selection mini menu).
pub fn show_no_activate(w: &WebviewWindow) {
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            let h = hwnd.0 as _;
            SetWindowPos(
                h,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

fn work_area(pt: POINT) -> RECT {
    unsafe {
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if !m.is_null() && GetMonitorInfoW(m, &mut mi) != 0 {
            mi.rcWork
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pos {
    Auto,
    Below,
    Above,
}

pub fn parse_pos(s: &str) -> Pos {
    match s {
        "below" => Pos::Below,
        "above" => Pos::Above,
        _ => Pos::Auto,
    }
}

fn place_mode(anchor: POINT, pw: i32, ph: i32, offset_y: i32, pos: Pos) -> (i32, i32) {
    let wa = work_area(anchor);
    let mut x = anchor.x - pw / 2;
    x = x.max(wa.left + 4).min((wa.right - pw - 4).max(wa.left + 4));
    let y = match pos {
        Pos::Below => anchor.y + offset_y,
        Pos::Above => anchor.y - ph - offset_y,
        Pos::Auto => {
            let y = anchor.y + offset_y;
            if y + ph > wa.bottom - 4 { anchor.y - ph - offset_y } else { y }
        }
    };
    let y = y.clamp(wa.top + 4, (wa.bottom - 4 - ph).max(wa.top + 4));
    (x, y)
}

pub fn place(anchor: POINT, pw: i32, ph: i32, offset_y: i32) -> (i32, i32) {
    place_mode(anchor, pw, ph, offset_y, Pos::Auto)
}

pub fn create_toolbar(app: &tauri::AppHandle) -> tauri::Result<WebviewWindow> {
    let w = WebviewWindowBuilder::new(app, "toolbar", WebviewUrl::App("toolbar.html".into()))
        .title("ClipLens Toolbar")
        .inner_size(320.0, 52.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .resizable(false)
        .shadow(false)
        .build()?;
    no_activate(&w);
    Ok(w)
}

pub fn ensure_bubble(app: &tauri::AppHandle) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window("bubble") {
        return Some(w);
    }
    let w = WebviewWindowBuilder::new(app, "bubble", WebviewUrl::App("bubble.html".into()))
        .title("ClipLens Bubble")
        .inner_size(280.0, 90.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .resizable(false)
        .shadow(false)
        .build()
        .ok()?;
    no_activate(&w);
    Some(w)
}

#[tauri::command]
pub async fn open_settings(app: tauri::AppHandle) {
    ensure_settings(&app);
}

pub fn ensure_settings(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.show();
        let _ = w.set_focus();
        let _ = app.emit_to("settings", "settings-open", serde_json::json!({}));
        return;
    }
    let Ok(w) = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("ClipLens 设置")
        .inner_size(780.0, 660.0)
        .min_inner_size(640.0, 480.0)
        .center()
        .build()
    else {
        return;
    };
    let w2 = w.clone();
    w.on_window_event(move |ev| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
            api.prevent_close();
            let _ = w2.hide();
        }
    });
}

/// Show a bubble payload; the frontend renders it and calls bubble_show.
pub fn push_bubble(mut payload: serde_json::Value) {
    let opacity = state().config.lock().unwrap().settings.bubble_opacity.clamp(40, 100);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("opacity".into(), serde_json::json!(opacity));
    }
    *state().pending_bubble.lock().unwrap() = Some(payload.clone());
    ensure_bubble(app());
    if BUBBLE_LOADED.load(Ordering::Relaxed) {
        let _ = app().emit_to("bubble", "bubble-data", payload);
    }
}

pub fn toolbar_max_width() -> f64 {
    let wa = work_area(GEOM.lock().unwrap().anchor);
    ((wa.right - wa.left - 8) as f64 / scale()).floor().max(1.0)
}

/// Resize around the collapsed toolbar so the button stays under the mouse.
/// Return true when the submenu should be drawn above the main row.
#[tauri::command]
pub fn toolbar_show(width: f64, height: f64, base_height: Option<f64>) -> Result<bool, String> {
    if base_height.is_some() && !TOOLBAR_VISIBLE.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let s = scale();
    let pw = (width * s).ceil() as i32;
    let ph = (height * s).ceil() as i32;
    let base_ph = (base_height.unwrap_or(height) * s).ceil() as i32;
    let anchor = GEOM.lock().unwrap().anchor;
    let (off_px, pos) = {
        let c = state().config.lock().unwrap();
        ((c.settings.offset_y as f64 * s) as i32, parse_pos(&c.settings.position))
    };
    let off = off_px;
    let w = match app().get_webview_window("toolbar") {
        Some(w) => w,
        None => {
            crate::diag::log("toolbar_show: toolbar window missing");
            return Err("toolbar window missing".into());
        }
    };
    let (x, base_y) = place_mode(anchor, pw, base_ph, off, pos);
    let wa = work_area(anchor);
    let extra = (ph - base_ph).max(0);
    let (above, y) = match pos {
        Pos::Above => (true, base_y - extra),
        Pos::Below => (false, base_y),
        Pos::Auto => {
            let room_above = base_y - wa.top - 4;
            let room_below = wa.bottom - 4 - (base_y + base_ph);
            let above = extra > room_below.max(0) && room_above > room_below;
            (above, if above { base_y - extra } else { base_y })
        }
    };
    let y = y.clamp(wa.top + 4, (wa.bottom - 4 - ph).max(wa.top + 4));
    crate::diag::log(format!(
        "toolbar_show: req {}x{} phys {}x{} at ({},{}) anchor=({},{})",
        width, height, pw, ph, x, y, anchor.x, anchor.y
    ));
    let _ = w.set_size(tauri::PhysicalSize::new(pw.max(1) as u32, ph.max(1) as u32));
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    show_no_activate(&w);
    GEOM.lock().unwrap().toolbar = RECT { left: x, top: y, right: x + pw, bottom: y + ph };
    TOOLBAR_VISIBLE.store(true, Ordering::Relaxed);
    if base_height.is_none() {
        *state().pending_toolbar.lock().unwrap() = None;
    }
    Ok(above)
}

#[tauri::command]
pub fn toolbar_hide() {
    crate::hook::hide_toolbar();
}

#[tauri::command]
pub fn toolbar_take() -> Option<serde_json::Value> {
    state().pending_toolbar.lock().unwrap().clone()
}

#[tauri::command]
pub fn bubble_show(width: f64, height: f64) -> Result<(), String> {
    let s = scale();
    let pw = (width * s).ceil() as i32;
    let ph = (height * s).ceil() as i32;
    let anchor = GEOM.lock().unwrap().anchor;
    let (off, pos) = {
        let c = state().config.lock().unwrap();
        ((c.settings.offset_y as f64 * s) as i32, parse_pos(&c.settings.position))
    };
    let w = app().get_webview_window("bubble").ok_or("bubble window missing")?;
    let (x, y) = place_mode(anchor, pw, ph, off, pos);
    let _ = w.set_size(tauri::PhysicalSize::new(pw.max(1) as u32, ph.max(1) as u32));
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    show_no_activate(&w);
    GEOM.lock().unwrap().bubble = RECT { left: x, top: y, right: x + pw, bottom: y + ph };
    BUBBLE_VISIBLE.store(true, Ordering::Relaxed);
    *state().pending_bubble.lock().unwrap() = None;
    Ok(())
}

#[tauri::command]
pub fn bubble_hide() {
    crate::hook::hide_bubble();
}

#[tauri::command]
pub fn bubble_pin(pinned: bool) {
    BUBBLE_PINNED.store(pinned, Ordering::Relaxed);
}

#[tauri::command]
pub fn bubble_ready() -> Option<serde_json::Value> {
    BUBBLE_LOADED.store(true, Ordering::Relaxed);
    state().pending_bubble.lock().unwrap().clone()
}

static MEMO_CLAMPING: AtomicBool = AtomicBool::new(false);

/// Show a window at an exact physical rectangle without activating it.
pub fn place_and_show_no_activate(w: &WebviewWindow, x: i32, y: i32, pw: i32, ph: i32) {
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            let h = hwnd.0 as _;
            SetWindowPos(
                h,
                HWND_TOPMOST,
                x,
                y,
                pw.max(1),
                ph.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

/// 创建临时备忘小窗：置顶、独立 label、右上角开始向左/向下不重叠错开、点叉真销毁、退出即无。
/// 必须在异步上下文调用（`run_action` 为 async），不能在同步主线程 command 内直接 build。
pub fn create_memo(text: &str) -> Result<(), String> {
    let s = scale();
    let pw = (320.0 * s).ceil() as i32;
    let ph = (170.0 * s).ceil() as i32;
    let margin = (16.0 * s).ceil() as i32;
    let gap = (12.0 * s).ceil() as i32;

    let anchor = GEOM.lock().unwrap().anchor;
    let wa = work_area(anchor);

    // 复用已释放的最小槽位，保证关闭某些窗口后新窗仍错开、不叠在现存窗口上
    let (slot, label) = {
        let used = state().memo_slots.lock().unwrap();
        let mut sl = 0usize;
        while used.values().any(|&v| v == sl) {
            sl += 1;
        }
        drop(used);
        let lbl = format!("memo-{}", state().counter.fetch_add(1, Ordering::Relaxed));
        state().memo_slots.lock().unwrap().insert(lbl.clone(), sl);
        (sl, lbl)
    };

    let avail_w = (wa.right - wa.left - 2 * margin).max(pw);
    let cols = ((avail_w + gap) / (pw + gap)).max(1) as usize;
    let col = slot % cols;
    let row = slot / cols;
    let mut x = wa.right - margin - pw - (col as i32) * (pw + gap);
    let mut y = wa.top + margin + (row as i32) * (ph + gap);
    // 极端多开排满屏幕高度时，阶梯微调且限制在工作区内，绝不越界
    if y + ph > wa.bottom - margin {
        x = wa.right - margin - pw - (((slot * 28) % 280) as i32);
        y = wa.top + margin + (((slot * 32) % 220) as i32);
    }
    x = x.clamp(wa.left + 2, (wa.right - pw - 2).max(wa.left + 2));
    y = y.clamp(wa.top + 2, (wa.bottom - ph - 2).max(wa.top + 2));

    state().pending_memos.lock().unwrap().insert(label.clone(), text.to_string());

    let w = match WebviewWindowBuilder::new(app(), &label, WebviewUrl::App("memo.html".into()))
        .title("ClipLens 临时备忘")
        .inner_size(320.0, 170.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .focused(false)
        .build()
    {
        Ok(w) => w,
        Err(e) => {
            state().memo_slots.lock().unwrap().remove(&label);
            state().pending_memos.lock().unwrap().remove(&label);
            return Err(format!("创建备忘窗口失败：{e}"));
        }
    };

    no_activate(&w);
    place_and_show_no_activate(&w, x, y, pw, ph);
    crate::diag::log(format!("memo created label={label} slot={slot} pos=({x},{y})"));

    let lbl_move = label.clone();
    let w_move = w.clone();
    w.on_window_event(move |ev| match ev {
        tauri::WindowEvent::Moved(pos) => {
            if MEMO_CLAMPING.load(Ordering::Relaxed) {
                return;
            }
            MEMO_CLAMPING.store(true, Ordering::Relaxed);
            let wa = work_area(POINT { x: pos.x + 40, y: pos.y + 16 });
            let nx = pos.x.clamp(wa.left, (wa.right - pw).max(wa.left));
            let ny = pos.y.clamp(wa.top, (wa.bottom - ph).max(wa.top));
            if nx != pos.x || ny != pos.y {
                let _ = w_move.set_position(tauri::PhysicalPosition::new(nx, ny));
            }
            MEMO_CLAMPING.store(false, Ordering::Relaxed);
        }
        tauri::WindowEvent::Destroyed => {
            state().memo_slots.lock().unwrap().remove(&lbl_move);
            state().pending_memos.lock().unwrap().remove(&lbl_move);
            crate::diag::log(format!("memo destroyed label={lbl_move}"));
        }
        _ => {}
    });

    Ok(())
}

#[tauri::command]
pub fn memo_take(label: String) -> Option<String> {
    state().pending_memos.lock().unwrap().remove(&label)
}
