use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{POINT, RECT};

use crate::ai::AiSession;
use crate::config::Config;

pub static APP: OnceLock<AppHandle> = OnceLock::new();
pub static TOOLBAR_VISIBLE: AtomicBool = AtomicBool::new(false);
pub static BUBBLE_VISIBLE: AtomicBool = AtomicBool::new(false);
pub static BUBBLE_PINNED: AtomicBool = AtomicBool::new(false);
pub static BUBBLE_LOADED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
pub struct Geom {
    pub toolbar: RECT,
    pub bubble: RECT,
    pub anchor: POINT,
}

const ZERO_RECT: RECT = RECT { left: 0, top: 0, right: 0, bottom: 0 };

pub static GEOM: Mutex<Geom> = Mutex::new(Geom {
    toolbar: ZERO_RECT,
    bubble: ZERO_RECT,
    anchor: POINT { x: 0, y: 0 },
});

pub struct AppState {
    pub config: Mutex<Config>,
    pub config_path: PathBuf,
    pub pending_text: Mutex<Option<String>>,
    pub pending_app: Mutex<String>,
    pub pending_url: Mutex<String>,
    pub pending_hwnd: Mutex<isize>,
    pub pending_toolbar: Mutex<Option<serde_json::Value>>,
    pub pending_bubble: Mutex<Option<serde_json::Value>>,
    pub pending_memos: Mutex<HashMap<String, String>>,
    pub memo_slots: Mutex<HashMap<String, usize>>,
    pub sessions: Mutex<HashMap<String, AiSession>>,
    pub http: reqwest::Client,
    pub counter: AtomicU64,
}

pub fn app() -> &'static AppHandle {
    APP.get().expect("app handle not ready")
}

pub fn state() -> &'static AppState {
    app().state::<AppState>().inner()
}

pub fn rect_contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

pub fn rect_dist(r: &RECT, x: i32, y: i32) -> i32 {
    let dx = (r.left - x).max(x - r.right).max(0);
    let dy = (r.top - y).max(y - r.bottom).max(0);
    (((dx * dx + dy * dy) as f64).sqrt()) as i32
}
