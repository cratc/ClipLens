use serde_json::json;
use tauri::Emitter;
use windows_sys::Win32::UI::Shell::ShellExecuteW;

use crate::clipboard;
use crate::config::{Action, Config};
use crate::state::*;
use crate::win;

#[tauri::command]
pub fn get_config() -> Config {
    state().config.lock().unwrap().clone()
}

#[tauri::command]
pub fn save_config(config: Config) -> Result<(), String> {
    crate::config::save_to(&state().config_path, &config)?;
    apply_autostart(config.settings.auto_start);
    *state().config.lock().unwrap() = config;
    let _ = app().emit("config-updated", json!({}));
    Ok(())
}

#[tauri::command]
pub fn open_config_file() {
    let path = state().config_path.to_string_lossy().to_string();
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
    }
}

fn apply_autostart(enabled: bool) {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if exe.is_empty() {
        return;
    }
    let args: Vec<String> = if enabled {
        vec![
            "add".into(),
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run".into(),
            "/v".into(), "ClipLens".into(),
            "/t".into(), "REG_SZ".into(),
            "/d".into(), format!("\"{}\"", exe),
            "/f".into(),
        ]
    } else {
        vec![
            "delete".into(),
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run".into(),
            "/v".into(), "ClipLens".into(),
            "/f".into(),
        ]
    };
    let _ = std::process::Command::new("reg")
        .args(&args)
        .creation_flags(0x08000000)
        .output();
}

#[tauri::command]
pub fn set_autostart(enabled: bool) {
    apply_autostart(enabled);
}

#[tauri::command]
pub fn copy_text(text: String) -> bool {
    clipboard::set_text(&text)
}

/// `async` for the same reason as `run_action`: it can lazily create the toast bubble window.
#[tauri::command]
pub async fn show_toast(text: String) {
    toast(&text);
}

/// NOTE: must stay `async`. A sync command runs on the main thread, and creating
/// a new WebviewWindow (bubble / AI window) from inside it deadlocks on Windows
/// (the WebView2 controller waits for the main-thread message loop that the
/// command handler is blocking), freezing all later toolbar events.
#[tauri::command]
pub async fn run_action(id: String, writing: Option<bool>) -> Result<(), String> {
    crate::diag::log(format!("run_action start id={id}"));
    let text_opt = state().pending_text.lock().unwrap().clone();
    let cfg = state().config.lock().unwrap().clone();
    let action = if writing == Some(true) {
        crate::config::writing_action(&id)
    } else {
        cfg.actions.iter().find(|a| a.id == id).cloned()
    }.ok_or("动作不存在")?;
    crate::hook::hide_toolbar();
    if action.kind == "builtin" && action.builtin == "speak" {
        let r = crate::tts::toggle_or_stop(text_opt.as_deref());
        crate::diag::log(format!("run_action speak result={r:?}"));
        return r;
    }
    let text = text_opt.ok_or("没有选中文本")?;
    let res = match action.kind.as_str() {
        "builtin" => run_builtin(&action.builtin, &text, &cfg),
        "command" => {
            run_command(&action, &text);
            Ok(())
        }
        "url" => run_url_action(&action, &text),
        "ai" => crate::ai::open_action(&action, &text),
        other => Err(format!("未知动作类型: {other}")),
    };
    match &res {
        Ok(_) => crate::diag::log(format!("run_action ok id={id}")),
        Err(e) => crate::diag::log(format!("run_action err id={id}: {e}")),
    }
    res
}

/// Test-only helper: sets pending_text when CLIPLENS_TEST_ACCEPT_INJECTED=1 is present.
/// Compiled out of release builds.
#[cfg(debug_assertions)]
#[tauri::command]
pub fn test_set_selection(text: String) -> Result<(), String> {
    let allowed = std::env::var("CLIPLENS_TEST_ACCEPT_INJECTED").map(|v| v == "1").unwrap_or(false);
    if !allowed {
        return Err("测试辅助接口未启用".into());
    }
    *state().pending_text.lock().unwrap() = Some(text);
    Ok(())
}

#[tauri::command]
pub fn get_pending_text() -> Option<String> {
    state().pending_text.lock().unwrap().clone()
}

/// Diagnostic log sink for the frontend (used sparsely: selection events, show results).
#[tauri::command]
pub fn diag_log(text: String) {
    crate::diag::log(format!("js: {text}"));
}

fn toast(text: &str) {
    win::push_bubble(json!({ "title": "", "text": text, "pinnable": false, "toast": true }));
}

fn bubble_result(title: &str, text: &str) {
    win::push_bubble(json!({ "title": title, "text": text, "pinnable": true, "toast": false }));
}

pub(crate) fn run_builtin(name: &str, text: &str, cfg: &Config) -> Result<(), String> {
    match name {
        "copy" => {
            if clipboard::set_text(text) {
                toast("已复制 ✓");
                Ok(())
            } else {
                Err("剪贴板被占用，复制失败".into())
            }
        }
        "append-clipboard" => {
            let cur = clipboard::read_text().unwrap_or_default();
            let new = if cur.trim().is_empty() {
                text.to_string()
            } else {
                format!("{}\n{}", cur, text)
            };
            if clipboard::set_text(&new) {
                toast(&format!("已追加 ✓ 共 {} 字符", new.chars().count()));
                Ok(())
            } else {
                Err("剪贴板被占用，追加失败".into())
            }
        }
        "memo" => crate::win::create_memo(text),
        "char-count" => {
            bubble_result("字数统计", &char_stats(text));
            Ok(())
        }
        "open-link" => {
            let t = text.trim();
            let url = if t.starts_with("http://") || t.starts_with("https://") {
                t.to_string()
            } else if t.starts_with("www.") || (t.contains('.') && !t.contains(' ') && !t.contains('\n')) {
                format!("https://{t}")
            } else {
                return Err("选中的内容不像链接".into());
            };
            let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
            let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
            }
            Ok(())
        }
        "quick-translate" => {
            // 按高级版放宽：上限 6000 字符，这里取 4000 留余量，避免超长段落直接报错。
            let text = text.chars().take(4000).collect::<String>();
            let cfg2 = cfg.clone();
            std::thread::spawn(move || {
                bubble_result("快译", &run_quick_translate(&text, &cfg2));
            });
            Ok(())
        }
        other => Err(format!("未知内置动作: {other}")),
    }
}

fn parse_quick_translate(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let segs = v.get(0)?.as_array()?;
    let mut out = String::new();
    for seg in segs {
        if let Some(s) = seg.get(0).and_then(|x| x.as_str()) {
            out.push_str(s);
        }
    }
    Some(out)
}

pub(crate) fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3400}'..='\u{4dbf}').contains(&c)
}

fn char_stats(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    let cjk = chars.iter().filter(|c| is_cjk(**c)).count();
    let digits = chars.iter().filter(|c| c.is_ascii_digit()).count();
    let punct = chars
        .iter()
        .filter(|&&c| {
            c.is_ascii_punctuation()
                || ('\u{3000}'..='\u{303f}').contains(&c)
                || ('\u{ff01}'..='\u{ff0f}').contains(&c)
                || ('\u{ff1a}'..='\u{ff20}').contains(&c)
                || ('\u{ff3b}'..='\u{ff40}').contains(&c)
                || ('\u{ff5b}'..='\u{ff65}').contains(&c)
        })
        .count();
    let en_words = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| s.chars().any(|c| c.is_ascii_alphabetic()))
        .count();
    let lines = text.lines().count();
    format!(
        "字数 {} · 总字符 {}\n中文 {} · 英文单词 {}\n数字 {} · 标点 {}\n行数 {}",
        cjk + en_words, total, cjk, en_words, digits, punct, lines
    )
}

fn run_command(action: &Action, text: &str) {
    use std::os::windows::process::CommandExt;
    let cmd = action.command.replace("{{text}}", text);
    let args: Vec<String> = action.args.iter().map(|a| a.replace("{{text}}", text)).collect();
    if let Err(e) = std::process::Command::new(&cmd)
        .args(&args)
        .creation_flags(0x08000000)
        .spawn()
    {
        bubble_result("命令动作", &format!("无法启动 {}：{}\n请确认程序已安装且路径正确。", cmd, e));
    }
}

/* ---------- 快译：百度翻译开放平台（首选）+ 免 Key 接口（备用） ---------- */

const BAIDU_ENDPOINT: &str = "https://fanyi-api.baidu.com/api/trans/vip/translate";

/// 本地判断翻译方向：汉字占比达到 20% 视为中文（译成英文），否则译成中文。
fn detect_target(text: &str) -> &'static str {
    let mut total = 0usize;
    let mut cjk = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_ascii_punctuation() {
            continue;
        }
        total += 1;
        if is_cjk(ch) {
            cjk += 1;
        }
    }
    if total == 0 {
        return "zh";
    }
    if (cjk as f32) / (total as f32) >= 0.2 { "en" } else { "zh" }
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())
}

fn translate_via_gtx(api: &str, text: &str, target: &str) -> Result<String, String> {
    let api = api.trim();
    if api.is_empty() {
        return Err("未配置免 Key 接口地址".into());
    }
    let base = if target == "en" {
        api.replace("tl=zh-CN", "tl=en").replace("tl=zh", "tl=en")
    } else {
        api.to_string()
    };
    let url = format!("{}{}", base, urlencode(text));
    let body = http_client()?
        .get(&url)
        .send()
        .map_err(|e| format!("网络请求失败：{e}"))?
        .text()
        .map_err(|e| e.to_string())?;
    parse_quick_translate(&body)
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "接口返回异常".to_string())
}

/// 高级版 QPS 为 10：两次请求至少间隔约 150ms，防止快速连点触发 54003。
fn baidu_throttle() {
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<std::time::Instant>>> =
        std::sync::OnceLock::new();
    let m = LAST.get_or_init(|| std::sync::Mutex::new(None));
    let mut g = m.lock().unwrap();
    if let Some(t) = *g {
        let min = std::time::Duration::from_millis(150);
        let elapsed = t.elapsed();
        if elapsed < min {
            std::thread::sleep(min - elapsed);
        }
    }
    *g = Some(std::time::Instant::now());
}

fn translate_via_baidu(appid: &str, secret: &str, text: &str, target: &str) -> Result<String, String> {
    crate::diag::log(format!(
        "快译-百度请求: 通用文本翻译 endpoint={}, chars={}, to={}",
        BAIDU_ENDPOINT,
        text.chars().count(),
        target
    ));
    baidu_throttle();
    let salt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let salt = format!("{}", salt);
    let sign = crate::md5::hex(format!("{}{}{}{}", appid, text, salt, secret).as_bytes());
    let body = http_client()?
        .post(BAIDU_ENDPOINT)
        .form(&[
            ("q", text),
            ("from", "auto"),
            ("to", target),
            ("appid", appid),
            ("salt", salt.as_str()),
            ("sign", sign.as_str()),
        ])
        .send()
        .map_err(|e| format!("网络请求失败：{e}"))?
        .text()
        .map_err(|e| e.to_string())?;
    parse_baidu(&body)
}

fn parse_baidu(body: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| "百度翻译返回了无法识别的内容".to_string())?;
    if let Some(code_v) = v.get("error_code") {
        let code = code_v
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| code_v.to_string());
        let msg = v.get("error_msg").and_then(|m| m.as_str()).unwrap_or("");
        return Err(baidu_error_message(&code, msg));
    }
    let arr = v
        .get("trans_result")
        .and_then(|x| x.as_array())
        .ok_or_else(|| "百度翻译返回结果为空".to_string())?;
    let mut out: Vec<String> = Vec::new();
    for item in arr {
        if let Some(dst) = item.get("dst").and_then(|x| x.as_str()) {
            out.push(dst.to_string());
        }
    }
    let joined = out.join("\n");
    if joined.trim().is_empty() {
        Err("百度翻译返回结果为空".into())
    } else {
        Ok(joined)
    }
}

fn baidu_error_message(code: &str, msg: &str) -> String {
    let desc = match code {
        "52001" => "请求超时，请重试",
        "52002" => "百度系统错误，请重试",
        "52003" => "未授权用户：AppID 不正确，或尚未开通「通用文本翻译」",
        "54000" => "必填参数为空",
        "54001" => "签名错误：请检查密钥是否填对",
        "54003" => "访问频率受限（免费版约 1 次/秒），请稍后再试",
        "54004" => "账户余额不足，免费额度可能已用完",
        "54005" => "长文本请求过于频繁，请稍后再试",
        "58000" => "客户端 IP 非法",
        "58001" => "译文语言方向不支持",
        "58002" => "服务当前已关闭",
        "90107" => "认证未通过或未生效",
        _ => return format!("错误码 {}：{}", code, msg),
    };
    format!("{}（{}）", desc, code)
}

fn baidu_ready(s: &crate::config::Settings) -> bool {
    !s.baidu_app_id.trim().is_empty() && !s.baidu_secret.trim().is_empty()
}

/// 快译主流程：按设置选择引擎，百度失败（或未配置）且开启回退时再试免 Key 接口。
fn run_quick_translate(text: &str, cfg: &Config) -> String {
    let s = &cfg.settings;
    let target = detect_target(text);
    let use_gtx_only = s.translate_engine == "gtx";
    let gtx_api = s.translate_api.trim();

    if use_gtx_only {
        return match translate_via_gtx(gtx_api, text, target) {
            Ok(t) => t,
            Err(e) => format!("免 Key 接口不可用：{e}\n可在 设置 → 常规设置 → 快译 中改用百度翻译。"),
        };
    }

    if !baidu_ready(s) {
        let hint = "未配置百度翻译：请在 设置 → 常规设置 → 快译 中填写 AppID 和密钥。";
        if s.translate_fallback && !gtx_api.is_empty() {
            return match translate_via_gtx(gtx_api, text, target) {
                Ok(t) => t,
                Err(e) => format!("{hint}\n备用接口也不可用：{e}"),
            };
        }
        return hint.to_string();
    }

    match translate_via_baidu(s.baidu_app_id.trim(), s.baidu_secret.trim(), text, target) {
        Ok(t) => t,
        Err(e) => {
            if s.translate_fallback && !gtx_api.is_empty() {
                match translate_via_gtx(gtx_api, text, target) {
                    Ok(t) => t,
                    Err(ge) => format!("百度翻译失败：{e}\n备用接口也不可用：{ge}"),
                }
            } else {
                format!("百度翻译失败：{e}")
            }
        }
    }
}

/// 设置页「测试翻译」按钮：用当前配置翻译一句英文样例（目标中文）。
#[tauri::command]
pub async fn test_translate() -> Result<String, String> {
    let s = state().config.lock().unwrap().settings.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sample = "Hello, world!";
        let target = detect_target(sample);
        if s.translate_engine == "gtx" {
            return translate_via_gtx(s.translate_api.trim(), sample, target);
        }
        if !baidu_ready(&s) {
            return Err("请先填写百度翻译 AppID 和密钥".into());
        }
        translate_via_baidu(s.baidu_app_id.trim(), s.baidu_secret.trim(), sample, target)
            .map_err(|e| format!("百度翻译失败：{e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/* ---------- 网页链接模板动作（配合浏览器油猴脚本或原生 ?q= 入口） ---------- */

/// URL 编码后的完整链接安全上限：再长可能触发 CDN/服务器 414，回退为剪贴板方案。
const MAX_URL_LEN: usize = 15000;

#[derive(Debug, PartialEq)]
enum WebUrlPlan {
    Open(String),
    CopyAndOpen { url: String, copy: String },
}

/// 组装发给网页的内容：prompt 留空=只发原文；含 {{text}}=替换占位；不含 {{text}}=提示词在前换行拼接。
fn compose_web_text(prompt: &str, text: &str) -> String {
    if prompt.trim().is_empty() {
        return text.to_string();
    }
    if prompt.contains("{{text}}") {
        return prompt.replace("{{text}}", text);
    }
    format!("{}\n\n{}", prompt.trim(), text)
}

fn plan_web_url(template: &str, prompt: &str, text: &str) -> Result<WebUrlPlan, String> {
    let tpl = template.trim();
    if !(tpl.starts_with("http://") || tpl.starts_with("https://")) {
        return Err("URL 模板需以 http:// 或 https:// 开头".into());
    }
    let composed = compose_web_text(prompt, text);
    if !tpl.contains("{{text}}") {
        return Ok(WebUrlPlan::CopyAndOpen {
            url: tpl.to_string(),
            copy: composed,
        });
    }
    let url = tpl.replace("{{text}}", &urlencode(&composed));
    if url.len() > MAX_URL_LEN {
        let clean = tpl.replace("{{text}}", "");
        return Ok(WebUrlPlan::CopyAndOpen { url: clean, copy: composed });
    }
    Ok(WebUrlPlan::Open(url))
}

pub(crate) fn open_external_url(u: &str) -> Result<(), String> {
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err(format!("不允许打开的链接: {u}"));
    }
    let wide: Vec<u16> = u.encode_utf16().chain(std::iter::once(0)).collect();
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if (r as usize) <= 32 {
        return Err("无法调用默认浏览器打开网页".into());
    }
    Ok(())
}

fn url_log_summary(u: &str) -> String {
    let base = u.split('?').next().unwrap_or(u);
    base.chars().take(160).collect()
}

fn run_url_action(action: &Action, text: &str) -> Result<(), String> {
    let plan = plan_web_url(&action.url, &action.prompt, text)?;
    match plan {
        WebUrlPlan::Open(u) => {
            crate::diag::log(format!("url action: open {}", url_log_summary(&u)));
            open_external_url(&u)?;
            Ok(())
        }
        WebUrlPlan::CopyAndOpen { url, copy } => {
            crate::diag::log("url action: fallback copy to clipboard + open clean url");
            if !clipboard::set_text(&copy) {
                return Err("复制到剪贴板失败".into());
            }
            open_external_url(&url)?;
            toast("文本较长或模板未含 {{text}}，已复制到剪贴板，请在网页里 Ctrl+V 粘贴");
            Ok(())
        }
    }
}

/// 内嵌配套油猴脚本源码，供设置页一键复制，打包后不依赖外部文件路径。
#[tauri::command]
pub fn get_userscript() -> String {
    include_str!("../../userscript/cliplens-web-ai.user.js").to_string()
}

#[cfg(test)]
mod tests {
    use super::{baidu_error_message, compose_web_text, detect_target, parse_baidu, plan_web_url, WebUrlPlan};

    #[test]
    fn detect_target_mixes_chinese_and_english() {
        assert_eq!(detect_target("Hello, world!"), "zh");
        assert_eq!(detect_target("今天天气不错"), "en");
        assert_eq!(detect_target("这个 API 怎么用"), "en");
        assert_eq!(detect_target("配置 API Key 的方法"), "en");
        assert_eq!(detect_target("Use the AppID field in settings"), "zh");
    }

    #[test]
    fn parse_baidu_success_joins_lines() {
        let body = r#"{"from":"en","to":"zh","trans_result":[{"src":"Hello","dst":"你好"},{"src":"world","dst":"世界"}]}"#;
        assert_eq!(parse_baidu(body).unwrap(), "你好\n世界");
    }

    #[test]
    fn parse_baidu_maps_error_codes() {
        let body = r#"{"error_code":"54001","error_msg":"Invalid Sign"}"#;
        let err = parse_baidu(body).unwrap_err();
        assert!(err.contains("签名错误"), "{err}");
        assert!(err.contains("54001"), "{err}");
        assert!(baidu_error_message("52003", "UNAUTHORIZED USER").contains("AppID"));
        assert!(baidu_error_message("99999", "weird").contains("99999"));
    }

    #[test]
    fn compose_web_text_modes() {
        assert_eq!(compose_web_text("", "原文"), "原文");
        assert_eq!(compose_web_text("请翻译：{{text}}", "a&b"), "请翻译：a&b");
        assert_eq!(compose_web_text("请总结", "原文"), "请总结\n\n原文");
    }

    #[test]
    fn plan_web_url_encodes_and_guards_length() {
        let p = plan_web_url(
            "https://www.doubao.com/chat/?cliplens_q={{text}}",
            "请翻译：{{text}}",
            "你好 & hi",
        )
        .unwrap();
        match p {
            WebUrlPlan::Open(u) => {
                assert!(u.starts_with("https://www.doubao.com/chat/?cliplens_q="));
                assert!(u.contains("%E4%BD%A0%E5%A5%BD"));
                assert!(u.contains("%26"));
            }
            _ => panic!("expected direct open"),
        }

        let long = "长".repeat(4000);
        let p2 = plan_web_url("https://www.doubao.com/chat/?cliplens_q={{text}}", "", &long).unwrap();
        match p2 {
            WebUrlPlan::CopyAndOpen { url, copy } => {
                assert_eq!(url, "https://www.doubao.com/chat/?cliplens_q=");
                assert_eq!(copy, long);
            }
            _ => panic!("long text must fall back to clipboard"),
        }

        assert!(plan_web_url("javascript:alert(1)", "", "x").is_err());
    }
}
