//! MioClip (.mioclipext) & PopClip (.popclipext / .popclipextz) extension converter.
//!
//! Runs strictly at import time (never affects runtime memory):
//! - Detects `Config.yaml` / `Config.yml` / `Config.json` when `manifest.json` is absent.
//! - Performs strict compatibility analysis:
//!   * Any blocking incompatibility (macOS-only actions, async/await, Node require/import,
//!     unsupported APIs, zero convertible actions) -> returns Err with detailed reasons.
//!   * Convertible packages -> produces a ClipLens `Manifest` + optional `main.js` +
//!     explicit list of `losses` (any degraded fields such as iconify icons, path auto-detect,
//!     ignored metadata) so the user can review and confirm before installation.

use std::path::{Path, PathBuf};
use serde_json::{json, Value};

use crate::ext::{ActionDef, Manifest, OptionSpec, Permissions};

const COMPAT_SHIM: &str = "var mioclip = cliplens;\nvar popclip = cliplens;\n";

const BUILTIN_ICONS: &[&str] = &[
    "copy", "clipboard", "translate", "globe", "sparkles", "bot", "brain", "wand",
    "lightbulb", "message", "zap", "flame", "rocket", "search", "link", "external",
    "paperclip", "scissors", "send", "share", "edit", "feather", "type", "heading",
    "bold", "italic", "underline", "strikethrough", "case-sensitive", "quote", "hash",
    "regex", "align", "align-left", "align-center", "list", "list-ordered", "check-square",
    "table", "columns", "eraser", "note", "book", "code", "terminal", "braces", "brackets",
    "binary", "bug", "cpu", "database", "server", "hard-drive", "cloud", "git-branch",
    "git-commit", "package", "puzzle", "plug", "command", "wrench", "settings", "sliders",
    "qr-code", "scan", "wifi", "lock", "unlock", "key", "shield", "shield-check", "eye",
    "eye-off", "file", "file-text", "file-code", "file-plus", "folder", "folder-open",
    "archive", "inbox", "save", "download", "upload", "trash", "calculator", "chart-bar",
    "chart-line", "pie-chart", "percent", "dollar", "yen", "wallet", "credit-card",
    "shopping-cart", "briefcase", "calendar", "clock", "timer", "hourglass", "history",
    "image", "camera", "video", "play", "music", "headphones", "mic", "volume",
    "volume-stop", "palette", "crop", "zoom-in", "zoom-out", "printer", "monitor",
    "smartphone", "star", "heart", "bookmark", "pin", "tag", "flag", "target", "compass",
    "award", "gift", "layers", "filter", "sort", "maximize", "repeat", "refresh", "undo",
    "redo", "check", "close", "plus", "minus", "arrow-up", "arrow-down", "arrow-left",
    "arrow-right", "info", "help", "power", "log-out", "sun", "moon", "mail", "bell",
    "phone", "at-sign", "rss", "user", "users", "thumbs-up", "smile", "home", "map-pin",
    "graduation-cap", "coffee", "plane",
];

#[derive(Debug)]
pub struct ConvertResult {
    pub source_format: String,
    pub manifest: Manifest,
    pub losses: Vec<String>,
}

/// Find a MioClip/PopClip config file inside `start` (or up to depth 3 subdirectories).
pub fn locate_foreign_config(start: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    fn check_dir(dir: &Path) -> Option<PathBuf> {
        for name in ["Config.yaml", "Config.yml", "Config.json", "config.yaml", "config.yml"] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
    if let Some(cfg) = check_dir(start) {
        return Ok(Some((start.to_path_buf(), cfg)));
    }
    fn scan(dir: &Path, depth: usize, found: &mut Vec<(PathBuf, PathBuf)>) {
        if depth > 3 || found.len() > 1 {
            return;
        }
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.filter_map(|x| x.ok()) {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true) {
                        continue;
                    }
                    if let Some(cfg) = check_dir(&p) {
                        found.push((p, cfg));
                    } else {
                        scan(&p, depth + 1, found);
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    scan(start, 1, &mut found);
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err("找到多个 Config.yaml / Config.json，请直接选择某一个具体扩展文件夹".into()),
    }
}

/// Extract a localized string (prefers zh-CN > zh > en > first string value).
fn pick_i18n(v: Option<&Value>) -> String {
    let Some(v) = v else { return String::new() };
    if let Some(s) = v.as_str() {
        return s.trim().to_string();
    }
    if let Some(obj) = v.as_object() {
        for key in ["zh-CN", "zh_CN", "zh-Hans", "zh", "en", "en-US"] {
            if let Some(s) = obj.get(key).and_then(|x| x.as_str()) {
                if !s.trim().is_empty() {
                    return s.trim().to_string();
                }
            }
        }
        for (_, val) in obj {
            if let Some(s) = val.as_str() {
                if !s.trim().is_empty() {
                    return s.trim().to_string();
                }
            }
        }
    }
    String::new()
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    let Some(v) = v else { return Vec::new() };
    if let Some(s) = v.as_str() {
        return if s.trim().is_empty() { Vec::new() } else { vec![s.trim().to_string()] };
    }
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    Vec::new()
}

fn map_icon(raw: &str, losses: &mut Vec<String>) -> String {
    let r = raw.trim();
    if r.is_empty() {
        return "svg:sparkles".into();
    }
    if r.starts_with("svg:") || r.starts_with("data:image/") {
        return r.to_string();
    }
    if let Some(txt) = r.strip_prefix("text:") {
        let t = txt.trim();
        return if t.is_empty() { "svg:sparkles".into() } else { t.to_string() };
    }
    if BUILTIN_ICONS.contains(&r) {
        return format!("svg:{r}");
    }
    if r.starts_with("iconify:") || r.starts_with("symbol:") || r.starts_with("square ") || r.starts_with("circle ") || r.ends_with(".svg") || r.ends_with(".png") {
        losses.push(format!("图标「{r}」暂不支持直接渲染，已降级为默认图标（安装后可在清单中修改）"));
        return "svg:sparkles".into();
    }
    // Single emoji or short text icon
    if r.chars().count() <= 4 {
        return r.to_string();
    }
    losses.push(format!("图标「{r}」已降级为默认图标"));
    "svg:sparkles".into()
}

fn sanitize_id(raw: &str, fallback_name: &str) -> String {
    let src = if !raw.trim().is_empty() { raw.trim() } else { fallback_name.trim() };
    let mut out = String::new();
    for ch in src.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() || ch == '/' {
            out.push('-');
        }
    }
    let out = out.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    let trimmed: String = out.chars().take(60).collect();
    if trimmed.is_empty() {
        "imported-ext".into()
    } else {
        trimmed
    }
}

fn convert_url_template(raw: &str) -> Result<String, String> {
    let mut u = raw.trim().to_string();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return Err(format!("URL 动作仅支持 http:// 或 https://（不支持 {u}）"));
    }
    u = u
        .replace("***", "{{text}}")
        .replace("{popclip text}", "{{text}}")
        .replace("{query}", "{{text}}");
    if !u.contains("{{text}}") && !u.contains("{{raw}}") {
        return Err(format!("URL 模板「{raw}」未包含文本占位符（***/{{{{text}}}}）"));
    }
    Ok(u)
}

fn inspect_js_compat(code: &str, label: &str, incompat: &mut Vec<String>, needs_shell: &mut bool) {
    let checks: &[(&str, &str)] = &[
        ("async function", "包含 async function（QuickJS 仅支持同步写法）"),
        ("async (", "包含 async 箭头函数（QuickJS 仅支持同步写法）"),
        ("async(", "包含 async 箭头函数（QuickJS 仅支持同步写法）"),
        ("await ", "包含 await 异步调用（QuickJS 仅支持同步写法）"),
        ("require(", "依赖 Node/CommonJS require() 模块"),
        ("module.exports", "使用 CommonJS module.exports 模块导出"),
        ("export default", "使用 ESM export default 语法"),
        ("axios", "依赖 axios 异步 HTTP 库"),
        ("popclip.pressKey", "依赖 macOS 按键模拟 API (popclip.pressKey)"),
        ("popclip.performKey", "依赖 macOS 按键模拟 API (popclip.performKey)"),
        ("pasteboard", "依赖 macOS pasteboard 专属 API"),
        ("util.applescript", "依赖 macOS AppleScript API"),
    ];
    for &(needle, reason) in checks {
        if code.contains(needle) {
            incompat.push(format!("动作「{label}」JS 脚本不兼容：{reason}"));
        }
    }
    if code.contains(".spawn(") || code.contains(".run(") {
        *needs_shell = true;
    }
}

fn map_after(raw: &str, losses: &mut Vec<String>) -> String {
    match raw.trim() {
        "" => "show-result".into(),
        "paste-result" | "copy-result" | "show-result" | "preview-result" | "none" => raw.trim().to_string(),
        "show-status" => {
            losses.push("after: show-status 已映射为 show-result".into());
            "show-result".into()
        }
        other => {
            losses.push(format!("after: {other} 不支持，已降级为 show-result"));
            "show-result".into()
        }
    }
}

fn map_requirements(raw: &[String], losses: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for r in raw {
        match r.as_str() {
            "text" | "url" | "email" | "path" | "file" | "folder" => out.push(r.clone()),
            "copy" | "paste" | "cut" | "httpurl" | "httpurls" => {
                if r == "httpurl" || r == "httpurls" {
                    out.push("url".into());
                } else {
                    losses.push(format!("显隐条件 requirements:{r} 在 ClipLens 中无需声明，已忽略"));
                }
            }
            other => {
                losses.push(format!("未知显隐条件 requirements:{other} 已忽略"));
            }
        }
    }
    out
}

pub fn convert_foreign_package(pkg_dir: &Path, cfg_path: &Path) -> Result<ConvertResult, String> {
    let raw = std::fs::read_to_string(cfg_path)
        .map_err(|e| format!("读取 {} 失败：{e}", cfg_path.display()))?;
    let root: Value = if cfg_path.extension().and_then(|s| s.to_str()).map(|e| e.eq_ignore_ascii_case("json")).unwrap_or(false) {
        serde_json::from_str(&raw).map_err(|e| format!("解析 Config.json 失败：{e}"))?
    } else {
        serde_yaml::from_str(&raw).map_err(|e| format!("解析 Config.yaml 失败：{e}"))?
    };

    let obj = root.as_object().ok_or("扩展配置文件根节点必须是对象")?;
    let source_format = if obj.contains_key("mioclip version") || raw.contains("mioclip.") {
        "MioClip"
    } else {
        "PopClip"
    }
    .to_string();

    let mut incompat: Vec<String> = Vec::new();
    let mut losses: Vec<String> = Vec::new();
    let mut needs_shell = false;

    // Platform check
    let platforms = str_list(obj.get("platforms"));
    if !platforms.is_empty() && !platforms.iter().any(|p| p.eq_ignore_ascii_case("windows")) {
        incompat.push(format!("该扩展声明仅支持平台 {:?}，不支持 Windows", platforms));
    }

    // Top-level macOS-only keys
    for bad_key in ["applescript", "applescript file", "shortcut", "shortcut name", "service name", "key combo", "shell script", "shell script file"] {
        if obj.get(bad_key).is_some() {
            incompat.push(format!("包含不支持的动作字段：{bad_key}（macOS / Shell 脚本扩展无法直接转换）"));
        }
    }

    let name = pick_i18n(obj.get("name"));
    let name = if name.is_empty() { "导入扩展".to_string() } else { name };
    let id_raw = obj.get("identifier").or_else(|| obj.get("id")).and_then(|v| v.as_str()).unwrap_or("");
    let id = sanitize_id(id_raw, &name);
    let version = obj.get("version").and_then(|v| v.as_str()).unwrap_or("1.0.0").to_string();
    let description = pick_i18n(obj.get("description"));
    let icon = map_icon(obj.get("icon").and_then(|v| v.as_str()).unwrap_or(""), &mut losses);

    // Options
    let mut options: Vec<OptionSpec> = Vec::new();
    if let Some(arr) = obj.get("options").and_then(|v| v.as_array()) {
        for o in arr {
            let Some(mo) = o.as_object() else { continue };
            let oid = mo.get("identifier").or_else(|| mo.get("id")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if oid.is_empty() {
                continue;
            }
            let label = pick_i18n(mo.get("label"));
            let desc = pick_i18n(mo.get("description"));
            let raw_type = mo.get("type").and_then(|v| v.as_str()).unwrap_or("string");
            let kind = match raw_type {
                "boolean" => "boolean",
                "multiple" | "select" => "select",
                "secret" => "secret",
                "number" => "number",
                "path" => {
                    if mo.contains_key("detect") {
                        losses.push(format!("选项「{}」的自动路径探测（detect）不支持，已转为文本输入框，安装后请手动填写路径", if label.is_empty() { &oid } else { &label }));
                    } else {
                        losses.push(format!("选项「{}」的文件选择器（path）已转为文本输入框", if label.is_empty() { &oid } else { &label }));
                    }
                    "string"
                }
                "heading" => continue,
                _ => "string",
            }
            .to_string();
            let opt_vals = str_list(mo.get("values").or_else(|| mo.get("options")));
            let opt_labels = str_list(mo.get("value labels").or_else(|| mo.get("valueLabels")));
            let default = mo.get("default value").or_else(|| mo.get("default")).cloned().unwrap_or(Value::Null);
            options.push(OptionSpec {
                id: oid,
                label: if label.is_empty() { String::new() } else { label },
                kind,
                default,
                options: opt_vals,
                value_labels: opt_labels,
                description: desc,
                multiline: false,
            });
        }
    }

    // Collect actions: either `actions: [...]` or top-level single action (`url` / `javascript` / `javascript file`)
    let raw_actions: Vec<Value> = if let Some(arr) = obj.get("actions").and_then(|v| v.as_array()) {
        arr.clone()
    } else if obj.contains_key("url") || obj.contains_key("javascript") || obj.contains_key("javascript file") {
        vec![root.clone()]
    } else {
        Vec::new()
    };

    let mut actions: Vec<ActionDef> = Vec::new();

    for (idx, item) in raw_actions.iter().enumerate() {
        let Some(ao) = item.as_object() else { continue };
        let title = {
            let t = pick_i18n(ao.get("title").or_else(|| ao.get("name")));
            if t.is_empty() { name.clone() } else { t }
        };
        let aid = ao
            .get("identifier")
            .or_else(|| ao.get("id"))
            .and_then(|v| v.as_str())
            .map(|s| sanitize_id(s, &title))
            .unwrap_or_else(|| format!("act{}", idx + 1));

        // Check unsupported action fields inside each action
        let mut action_bad = false;
        for bad_key in ["applescript", "applescript file", "shortcut", "shortcut name", "service name", "key combo", "shell script", "shell script file"] {
            if ao.get(bad_key).is_some() {
                incompat.push(format!("动作「{title}」使用了不支持的 {bad_key}"));
                action_bad = true;
            }
        }
        if action_bad {
            continue;
        }

        let act_icon = ao
            .get("icon")
            .and_then(|v| v.as_str())
            .map(|s| map_icon(s, &mut losses))
            .unwrap_or_else(|| icon.clone());
        let reqs = map_requirements(&str_list(ao.get("requirements")), &mut losses);
        let regex = ao.get("regex").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let required_apps = str_list(ao.get("required apps").or_else(|| ao.get("requiredApps")));
        let excluded_apps = str_list(ao.get("excluded apps").or_else(|| ao.get("excludedApps")));
        let after = map_after(ao.get("after").and_then(|v| v.as_str()).unwrap_or(""), &mut losses);

        if let Some(url_raw) = ao.get("url").and_then(|v| v.as_str()) {
            match convert_url_template(url_raw) {
                Ok(u) => {
                    actions.push(ActionDef {
                        id: aid,
                        title,
                        icon: act_icon,
                        kind: "url".into(),
                        url: u,
                        requirements: reqs,
                        regex,
                        required_apps,
                        excluded_apps,
                        ..empty_action()
                    });
                }
                Err(e) => incompat.push(format!("动作「{title}」：{e}")),
            }
        } else if let Some(js_raw) = ao.get("javascript").and_then(|v| v.as_str()) {
            inspect_js_compat(js_raw, &title, &mut incompat, &mut needs_shell);
            let wrapped = format!("{COMPAT_SHIM}{js_raw}");
            actions.push(ActionDef {
                id: aid,
                title,
                icon: act_icon,
                kind: "js".into(),
                script: wrapped,
                after,
                requirements: reqs,
                regex,
                required_apps,
                excluded_apps,
                ..empty_action()
            });
        } else if let Some(js_file) = ao.get("javascript file").and_then(|v| v.as_str()) {
            let rel = js_file.trim();
            let full = pkg_dir.join(rel);
            match std::fs::read_to_string(&full) {
                Ok(code) => {
                    inspect_js_compat(&code, &title, &mut incompat, &mut needs_shell);
                    let wrapped = format!("{COMPAT_SHIM}{code}");
                    // Inline directly so top-level `return ...` works identically to PopClip/MioClip
                    actions.push(ActionDef {
                        id: aid,
                        title,
                        icon: act_icon,
                        kind: "js".into(),
                        script: wrapped,
                        after,
                        requirements: reqs,
                        regex,
                        required_apps,
                        excluded_apps,
                        ..empty_action()
                    });
                }
                Err(e) => incompat.push(format!("动作「{title}」引用的脚本 {rel} 无法读取：{e}")),
            }
        } else {
            incompat.push(format!("动作「{title}」既不是 url 也不是 javascript，无法转换"));
        }
    }

    if actions.is_empty() && incompat.is_empty() {
        incompat.push("扩展中未找到可转换的 actions".into());
    }

    if !incompat.is_empty() {
        let mut msg = format!("检测到 {source_format} 扩展「{name}」存在不兼容项，无法转换：\n");
        for (i, r) in incompat.iter().enumerate() {
            msg.push_str(&format!("{}. {}\n", i + 1, r));
        }
        msg.push_str("\n建议：可点击上方「用 AI 生成扩展」，直接描述想要的功能由 AI 生成原生扩展。");
        return Err(msg);
    }

    if needs_shell {
        losses.push("脚本调用了外部进程（spawn/run），转换后已声明 permissions.shell = true，请确认来源可信".into());
    }

    // Deduplicate losses
    let mut uniq_losses = Vec::new();
    for l in losses {
        if !uniq_losses.contains(&l) {
            uniq_losses.push(l);
        }
    }

    let manifest = Manifest {
        id,
        name,
        version,
        icon,
        description,
        builtin: false,
        timeout_ms: 20_000,
        memory_mb: 32,
        permissions: Permissions {
            network: true,
            clipboard: true,
            open_url: true,
            shell: needs_shell,
        },
        options,
        actions,
    };

    Ok(ConvertResult {
        source_format,
        manifest,
        losses: uniq_losses,
    })
}

fn empty_action() -> ActionDef {
    serde_json::from_value(json!({})).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_mioclip_url_and_sync_js_cleanly() {
        let dir = std::env::temp_dir().join(format!("cl-conv-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let yaml = r#"
name:
  en: Base64
  zh-CN: Base64 编解码
identifier: com.mioclip.extension.base64
icon: "text:B64"
options:
  - identifier: url_safe
    label:
      zh: URL 安全模式
    type: boolean
    default value: false
actions:
  - title: Base64 编码
    identifier: encode
    javascript: |
      return btoa(mioclip.input.text);
    requirements: [text]
    after: paste-result
  - title: 搜一下
    url: https://www.baidu.com/s?wd=***
    requirements: [text]
"#;
        let cfg_p = dir.join("Config.yaml");
        std::fs::write(&cfg_p, yaml).unwrap();
        let res = convert_foreign_package(&dir, &cfg_p).unwrap();
        assert_eq!(res.source_format, "MioClip");
        assert_eq!(res.manifest.name, "Base64 编解码");
        assert_eq!(res.manifest.id, "com.mioclip.extension.base64");
        assert_eq!(res.manifest.actions.len(), 2);
        assert_eq!(res.manifest.actions[1].url, "https://www.baidu.com/s?wd={{text}}");
        assert!(res.manifest.actions[0].script.contains("var mioclip = cliplens;"));
        assert!(res.losses.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_incompatible_applescript_and_async_js() {
        let dir = std::env::temp_dir().join(format!("cl-conv-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let yaml = r#"
name: Async Tool
identifier: com.demo.async
actions:
  - title: Fetch
    javascript: |
      async function go() { const r = await fetch("https://example.com"); return r; }
  - title: Mac Script
    applescript: 'display dialog "hi"'
"#;
        let cfg_p = dir.join("Config.yaml");
        std::fs::write(&cfg_p, yaml).unwrap();
        let err = convert_foreign_package(&dir, &cfg_p).unwrap_err();
        assert!(err.contains("不兼容"), "{err}");
        assert!(err.contains("async"), "{err}");
        assert!(err.contains("applescript"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
