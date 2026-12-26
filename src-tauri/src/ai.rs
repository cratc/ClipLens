use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use futures_util::StreamExt;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

use crate::config::{Action, Config, Provider};
use crate::state::*;
use crate::win;

#[derive(Clone, Serialize)]
pub struct Turn {
    pub display: String,
    pub api: String,
    pub answer: String,
    pub reasoning: String,
}

pub struct AiSession {
    pub label: String,
    pub action_name: String,
    pub context: String,
    pub use_context_system: bool,
    pub provider: String,
    pub model: String,
    pub turns: Vec<Turn>,
    pub started: bool,
    pub source_hwnd: isize,
    pub streaming: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) fn resolve_provider(cfg: &Config, id: &str) -> Option<Provider> {
    if !id.is_empty() {
        if let Some(p) = cfg.providers.iter().find(|p| p.id == id && p.enabled) {
            return Some(p.clone());
        }
    }
    cfg.providers.iter().find(|p| p.enabled).cloned()
}

fn first_turn(action: &Action, text: &str) -> Option<Turn> {
    let prompt = if action.prompt.trim().is_empty() {
        if action.id != "ai-ask" {
            return None;
        }
        "如果选中文字是在提问，直接回答；如果不是问题，用简洁中文解释其含义。\n\n{{text}}"
    } else {
        action.prompt.as_str()
    };
    Some(Turn {
        display: text.to_string(),
        api: prompt.replace("{{text}}", text),
        answer: String::new(),
        reasoning: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::first_turn;
    use crate::config::default_actions;

    #[test]
    fn builtin_ai_actions_include_selection_in_first_turn() {
        let mut actions = default_actions();
        actions.extend(crate::config::writing_actions().map(|(id, _)| crate::config::writing_action(id).unwrap()));
        let selection = "这是什么意思？\n第二行";
        for action in actions.iter().filter(|a| a.kind == "ai") {
            let turn = first_turn(action, selection).unwrap();
            assert_eq!(turn.display, selection);
            assert!(turn.api.ends_with(selection), "{} did not include selection", action.id);
        }
    }

    #[test]
    fn existing_custom_prompts_and_manual_actions_keep_working() {
        let mut action = default_actions().into_iter().find(|a| a.id == "ai-ask").unwrap();
        action.prompt = "自定义：{{text}}".into();
        assert_eq!(first_turn(&action, "原文").unwrap().api, "自定义：原文");
        action.id = "custom-ai".into();
        action.prompt = "  ".into();
        assert!(first_turn(&action, "原文").is_none());
    }
}

pub fn open_action(action: &Action, text: &str) -> Result<(), String> {
    if text.chars().count() > 20000 {
        return Err("选中文本超过 20000 字符，请缩短后再试".into());
    }
    let cfg = state().config.lock().unwrap().clone();
    let provider = resolve_provider(&cfg, &action.provider)
        .ok_or("没有可用的服务商，请先在设置中配置并启用")?;
    let model = if action.model.is_empty() {
        provider.models.first().cloned().unwrap_or_default()
    } else {
        action.model.clone()
    };
    if model.is_empty() {
        return Err("该服务商没有配置模型".into());
    }
    let n = state().counter.fetch_add(1, Ordering::Relaxed);
    let label = format!("ai-{n}");
    crate::diag::log(format!("ai open_action: session={label} model={model}"));
    let turns: Vec<_> = first_turn(action, text).into_iter().collect();
    let use_system = turns.is_empty();
    let source_hwnd = *state().pending_hwnd.lock().unwrap();
    let session = AiSession {
        label: label.clone(),
        action_name: action.name.clone(),
        context: text.to_string(),
        use_context_system: use_system,
        provider: provider.id.clone(),
        model,
        turns,
        started: false,
        source_hwnd,
        streaming: Arc::new(AtomicBool::new(false)),
        cancel: Arc::new(AtomicBool::new(false)),
    };
    state().sessions.lock().unwrap().insert(label.clone(), session);

    let anchor = GEOM.lock().unwrap().anchor;
    let w = WebviewWindowBuilder::new(app(), &label, WebviewUrl::App("ai.html".into()))
        .title(format!("{} · ClipLens", action.name))
        .inner_size(560.0, 640.0)
        .min_inner_size(380.0, 320.0)
        .always_on_top(true)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    crate::diag::log(format!("ai open_action: window built {label}"));
    let s = win::scale();
    let (x, y) = win::place(anchor, (560.0 * s) as i32, (640.0 * s) as i32, (24.0 * s) as i32);
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    let shown = w.show();
    crate::diag::log(format!("ai open_action: show={shown:?} at ({x},{y}) scale={s}"));
    let lbl = label.clone();
    w.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            if let Some(s) = state().sessions.lock().unwrap().remove(&lbl) {
                s.cancel.store(true, Ordering::Relaxed);
            }
        }
    });
    Ok(())
}

fn build_messages(s: &AiSession) -> Vec<Value> {
    let mut msgs = Vec::new();
    if s.use_context_system {
        msgs.push(json!({
            "role": "system",
            "content": format!("用户划选了以下文本，作为后续对话的上下文：\n\n{}", s.context)
        }));
    }
    for t in &s.turns {
        msgs.push(json!({ "role": "user", "content": t.api }));
        if !t.answer.is_empty() {
            msgs.push(json!({ "role": "assistant", "content": t.answer }));
        }
    }
    msgs
}

fn append_to_last(label: &str, text: &str, reasoning: bool) {
    let mut sessions = state().sessions.lock().unwrap();
    if let Some(s) = sessions.get_mut(label) {
        if let Some(t) = s.turns.last_mut() {
            if reasoning {
                t.reasoning.push_str(text);
            } else {
                t.answer.push_str(text);
            }
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

async fn run_stream(
    http: reqwest::Client,
    provider: Provider,
    model: String,
    msgs: Vec<Value>,
    cancel: Arc<AtomicBool>,
    label: String,
) -> Result<bool, String> {
    let emit = |v: Value| {
        let _ = app().emit_to(&label, "ai-event", v);
    };
    let url = format!("{}/chat/completions", provider.base_url.trim_end_matches('/'));
    let mut req = http
        .post(&url)
        .json(&json!({ "model": model, "messages": msgs, "stream": true }));
    if !provider.api_key.is_empty() {
        req = req.bearer_auth(&provider.api_key);
    }
    let resp = req.send().await.map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("HTTP {}: {}", status, truncate(&body, 300)));
    }
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // Tolerant fallback: some relays ignore stream=true and return plain JSON.
    if !ct.contains("text/event-stream") {
        let body = resp.text().await.map_err(|e| format!("读取响应失败: {e}"))?;
        let v: Value = serde_json::from_str(&body)
            .map_err(|_| format!("响应不是有效 JSON: {}", truncate(&body, 200)))?;
        if let Some(err) = v.get("error") {
            if !err.is_null() {
                return Err(format!("接口错误: {err}"));
            }
        }
        let msg = &v["choices"][0]["message"];
        let reasoning = msg["reasoning_content"].as_str().unwrap_or("");
        let content = msg["content"].as_str().unwrap_or("");
        if !reasoning.is_empty() {
            append_to_last(&label, reasoning, true);
            emit(json!({ "t": "reasoning", "d": reasoning }));
        }
        if content.is_empty() {
            return Err("模型返回了空内容".into());
        }
        append_to_last(&label, content, false);
        emit(json!({ "t": "delta", "d": content }));
        return Ok(false);
    }

    let mut stream = resp.bytes_stream();
    let mut buf = Vec::<u8>::new();
    let mut got_any = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let chunk = match tokio::time::timeout(Duration::from_secs(90), stream.next()).await {
            Err(_) => return Err("读取超时（90 秒无数据），已保留生成内容".into()),
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(format!("连接中断: {e}，已保留生成内容")),
            Ok(Some(Ok(b))) => b,
        };
        // Keep network chunks as bytes until a full line is available. A chunk
        // boundary can split a single UTF-8 character in the model's answer.
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim();
            // Tolerant: skip heartbeat comments and blank lines.
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let payload = line.strip_prefix("data:").map(|s| s.trim()).unwrap_or(line);
            if payload == "[DONE]" {
                return Ok(false);
            }
            let v: Value = match serde_json::from_str(payload) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(err) = v.get("error") {
                if !err.is_null() {
                    return Err(format!("接口错误: {err}"));
                }
            }
            let delta = &v["choices"][0]["delta"];
            if let Some(r) = delta["reasoning_content"].as_str().or(delta["reasoning"].as_str()) {
                if !r.is_empty() {
                    got_any = true;
                    append_to_last(&label, r, true);
                    emit(json!({ "t": "reasoning", "d": r }));
                }
            }
            if let Some(c) = delta["content"].as_str() {
                if !c.is_empty() {
                    got_any = true;
                    append_to_last(&label, c, false);
                    emit(json!({ "t": "delta", "d": c }));
                }
            }
        }
    }
    // Tolerant: stream ended without [DONE] is still a normal finish.
    if !got_any {
        return Err("模型没有返回内容（流为空）".into());
    }
    Ok(false)
}

pub fn start_stream(label: &str) {
    let (msgs, provider, model, cancel, streaming) = {
        let sessions = state().sessions.lock().unwrap();
        let Some(s) = sessions.get(label) else { return };
        if s.streaming.load(Ordering::Relaxed) {
            return;
        }
        let cfg = state().config.lock().unwrap();
        let Some(p) = resolve_provider(&cfg, &s.provider) else {
            drop(cfg);
            let _ = app().emit_to(label, "ai-event", json!({ "t": "error", "msg": "服务商不可用，请在设置中检查" }));
            return;
        };
        s.streaming.store(true, Ordering::Relaxed);
        s.cancel.store(false, Ordering::Relaxed);
        (build_messages(s), p, s.model.clone(), s.cancel.clone(), s.streaming.clone())
    };
    let label = label.to_string();
    let http = state().http.clone();
    tauri::async_runtime::spawn(async move {
        let _ = app().emit_to(&label, "ai-event", json!({ "t": "start" }));
        let result = run_stream(http, provider, model, msgs, cancel, label.clone()).await;
        streaming.store(false, Ordering::Relaxed);
        match result {
            Ok(true) => { let _ = app().emit_to(&label, "ai-event", json!({ "t": "stopped" })); }
            Ok(false) => { let _ = app().emit_to(&label, "ai-event", json!({ "t": "done" })); }
            Err(e) => { let _ = app().emit_to(&label, "ai-event", json!({ "t": "error", "msg": e })); }
        }
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub label: String,
    pub action_name: String,
    pub context: String,
    pub use_context_system: bool,
    pub turns: Vec<Turn>,
    pub provider: String,
    pub model: String,
    pub streaming: bool,
    pub providers: Vec<Value>,
}

#[tauri::command]
pub fn ai_get_session(session_id: String) -> Result<SessionView, String> {
    let sessions = state().sessions.lock().unwrap();
    let s = sessions.get(&session_id).ok_or("会话不存在")?;
    let cfg = state().config.lock().unwrap();
    let providers: Vec<Value> = cfg
        .providers
        .iter()
        .filter(|p| p.enabled)
        .map(|p| json!({ "id": p.id, "name": p.name, "models": p.models }))
        .collect();
    Ok(SessionView {
        label: s.label.clone(),
        action_name: s.action_name.clone(),
        context: s.context.clone(),
        use_context_system: s.use_context_system,
        turns: s.turns.clone(),
        provider: s.provider.clone(),
        model: s.model.clone(),
        streaming: s.streaming.load(Ordering::Relaxed),
        providers,
    })
}

#[tauri::command]
pub fn ai_ready(session_id: String) {
    let need_start = {
        let mut sessions = state().sessions.lock().unwrap();
        let Some(s) = sessions.get_mut(&session_id) else { return };
        if s.started {
            false
        } else {
            s.started = true;
            !s.use_context_system && !s.turns.is_empty()
        }
    };
    if need_start {
        start_stream(&session_id);
    }
}

#[tauri::command]
pub fn ai_send(session_id: String, text: String) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("问题不能为空".into());
    }
    {
        let mut sessions = state().sessions.lock().unwrap();
        let s = sessions.get_mut(&session_id).ok_or("会话不存在")?;
        if s.streaming.load(Ordering::Relaxed) {
            return Err("正在生成中，请先停止或等待完成".into());
        }
        s.turns.push(Turn {
            display: text.clone(),
            api: text,
            answer: String::new(),
            reasoning: String::new(),
        });
    }
    start_stream(&session_id);
    Ok(())
}

#[tauri::command]
pub fn ai_stop(session_id: String) {
    let sessions = state().sessions.lock().unwrap();
    if let Some(s) = sessions.get(&session_id) {
        s.cancel.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn ai_regenerate(session_id: String, provider: String, model: String) -> Result<(), String> {
    {
        let mut sessions = state().sessions.lock().unwrap();
        let s = sessions.get_mut(&session_id).ok_or("会话不存在")?;
        if s.streaming.load(Ordering::Relaxed) {
            return Err("正在生成中".into());
        }
        if !provider.is_empty() {
            s.provider = provider;
        }
        if !model.is_empty() {
            s.model = model;
        }
        if s.turns.is_empty() {
            return Ok(());
        }
        if let Some(t) = s.turns.last_mut() {
            t.answer.clear();
            t.reasoning.clear();
        }
    }
    start_stream(&session_id);
    Ok(())
}

/// 将 AI 回答写回原划词窗口：把焦点归还给原窗口，再模拟 Ctrl+V 替换当前选区。
#[tauri::command]
pub async fn ai_replace_selection(session_id: String, text: String) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("没有可替换的内容".into());
    }
    let source_hwnd = {
        let sessions = state().sessions.lock().unwrap();
        sessions.get(&session_id).map(|s| s.source_hwnd).unwrap_or(0)
    };
    if source_hwnd == 0 || unsafe { IsWindow(source_hwnd as _) } == 0 {
        let _ = crate::clipboard::set_text(&text);
        return Err("原窗口已关闭或无法定位，已把结果复制到剪贴板，请手动粘贴".into());
    }
    let sid = session_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 先把焦点切回原窗口（本进程当前为前台进程，Win32 允许直接交还焦点）
        let ok = unsafe { SetForegroundWindow(source_hwnd as _) } != 0;
        if !ok {
            if let Some(w) = app().get_webview_window(&sid) {
                let _ = w.hide();
            }
            let _ = unsafe { SetForegroundWindow(source_hwnd as _) };
        }
        std::thread::sleep(Duration::from_millis(120));
        crate::clipboard::paste_text(&text)
    })
    .await
    .map_err(|e| format!("替换原文任务异常：{e}"))?
}
