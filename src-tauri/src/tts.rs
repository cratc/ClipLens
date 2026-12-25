//! 本地离线朗读（WebView2 speechSynthesis，跑在常驻隐藏页 "speech" 中，不调用任何网络接口）。
//! 状态真值保存在后端 SPEAKING，工具条隐藏后依然准确：朗读中再次点击 = 停止发声。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use serde_json::json;
use tauri::{AppHandle, Emitter, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::state::app;

static SPEAKING: AtomicBool = AtomicBool::new(false);
static SPEECH_READY: AtomicBool = AtomicBool::new(false);
static PENDING_SPEECH: Mutex<Option<String>> = Mutex::new(None);

pub fn is_speaking() -> bool {
    SPEAKING.load(Ordering::Relaxed)
}

/// 常驻隐藏语音宿主页面（启动即建好，不随工具条 hide 被节流）。
pub fn create_speech_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let w = WebviewWindowBuilder::new(app, "speech", WebviewUrl::App("speech.html".into()))
        .title("ClipLens Speech")
        .inner_size(120.0, 80.0)
        .visible(false)
        .focused(false)
        .decorations(false)
        .skip_taskbar(true)
        .build()?;
    crate::win::no_activate(&w);
    Ok(w)
}

/// 点击工具条「朗读」：未在朗读则从头开始读；正在朗读则停止发声。
pub fn toggle_or_stop(text: Option<&str>) -> Result<(), String> {
    if is_speaking() {
        SPEAKING.store(false, Ordering::Relaxed);
        if SPEECH_READY.load(Ordering::Relaxed) {
            let _ = app().emit_to("speech", "speak-stop", json!({}));
        }
        crate::diag::log("tts: stop by user click");
        return Ok(());
    }

    let Some(t) = text.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Err("没有选中文本".into());
    };
    // 新朗读前先把状态置为朗读中，并通知旧朗读停掉（后端与页面双层 token 保护）
    SPEAKING.store(true, Ordering::Relaxed);
    *PENDING_SPEECH.lock().unwrap() = Some(t.to_string());
    if SPEECH_READY.load(Ordering::Relaxed) {
        if let Some(txt) = PENDING_SPEECH.lock().unwrap().take() {
            let _ = app().emit_to("speech", "speak-start", json!({ "text": txt }));
        }
    }
    crate::diag::log(format!("tts: start reading {} chars", t.chars().count()));
    Ok(())
}

/// speech.html 加载完成后调用：标记就绪并取回启动前可能暂存的朗读文本。
#[tauri::command]
pub fn speech_ready() -> Option<String> {
    SPEECH_READY.store(true, Ordering::Relaxed);
    PENDING_SPEECH.lock().unwrap().take()
}

/// 语音结束/出错/取消时由 speech.js 回报，复位朗读状态。
#[tauri::command]
pub fn speak_status() -> bool {
    is_speaking()
}

#[tauri::command]
pub fn speech_state(speaking: bool) {
    SPEAKING.store(speaking, Ordering::Relaxed);
    if !speaking {
        PENDING_SPEECH.lock().unwrap().take();
    }
}
