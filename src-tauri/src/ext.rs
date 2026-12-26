//! ClipLens native extension system (manifest.json + main.js / inline JS, QuickJS).
//!
//! Extensions live in `%APPDATA%\ClipLens\extensions\<id>\`. Metadata cache lives in
//! RAM only (no scripts preloaded); scripts are read from disk lazily at click time
//! so editing main.js takes effect on the very next click without restarting.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::Emitter;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use crate::ext_js::{self, ScriptEnv};
use crate::state::{app, state};

fn yes() -> bool { true }
fn d_version() -> String { "1.0.0".into() }
fn d_icon() -> String { "svg:sparkles".into() }
fn d_timeout() -> u64 { 20000 }
fn d_mem() -> u32 { 32 }
fn d_opt_string() -> String { "string".into() }
fn d_window() -> String { "window".into() }

/* ==================== Manifest schema ==================== */

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    #[serde(default = "yes")]
    pub network: bool,
    #[serde(default = "yes")]
    pub clipboard: bool,
    #[serde(default = "yes")]
    pub open_url: bool,
    #[serde(default)]
    pub shell: bool,
}

impl Default for Permissions {
    fn default() -> Self {
        Self { network: true, clipboard: true, open_url: true, shell: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionSpec {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(rename = "type", default = "d_opt_string")]
    pub kind: String,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub value_labels: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub multiline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionDef {
    #[serde(default)]
    pub id: String,
    #[serde(default, alias = "name")]
    pub title: String,
    #[serde(default)]
    pub icon: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub script: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub script_file: String,
    #[serde(default)]
    pub after: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "d_window")]
    pub display: String,
    #[serde(default)]
    pub builtin: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub requirements: Vec<String>,
    #[serde(default)]
    pub regex: String,
    #[serde(default, alias = "required apps")]
    pub required_apps: Vec<String>,
    #[serde(default, alias = "excluded apps")]
    pub excluded_apps: Vec<String>,
    #[serde(default, alias = "required domains")]
    pub required_domains: Vec<String>,
    #[serde(default, alias = "excluded domains")]
    pub excluded_domains: Vec<String>,
    #[serde(default)]
    pub submenu: Vec<ActionDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default = "d_version")]
    pub version: String,
    #[serde(default = "d_icon")]
    pub icon: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default = "d_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "d_mem")]
    pub memory_mb: u32,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub options: Vec<OptionSpec>,
    #[serde(default)]
    pub actions: Vec<ActionDef>,
}

fn normalize_manifest(m: &mut Manifest) {
    m.timeout_ms = m.timeout_ms.clamp(1000, 120_000);
    m.memory_mb = m.memory_mb.clamp(8, 128);
    let mut used = std::collections::HashSet::new();
    for (i, a) in m.actions.iter_mut().enumerate() {
        if a.id.trim().is_empty() {
            a.id = format!("act{}", i + 1);
        }
        dedupe_id(&mut a.id, &mut used);
        if a.title.trim().is_empty() {
            a.title = a.id.clone();
        }
        normalize_children(&mut a.submenu, &a.id, &mut used);
    }
}

fn normalize_children(list: &mut [ActionDef], parent: &str, used: &mut std::collections::HashSet<String>) {
    for (j, c) in list.iter_mut().enumerate() {
        if c.id.trim().is_empty() {
            c.id = format!("{}_{}", parent, j + 1);
        }
        dedupe_id(&mut c.id, used);
        if c.title.trim().is_empty() {
            c.title = c.id.clone();
        }
    }
}

fn dedupe_id(id: &mut String, used: &mut std::collections::HashSet<String>) {
    if used.insert(id.clone()) {
        return;
    }
    let base = id.clone();
    let mut n = 2;
    loop {
        let cand = format!("{}_{}", base, n);
        if used.insert(cand.clone()) {
            *id = cand;
            return;
        }
        n += 1;
    }
}

fn valid_ext_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false)
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn action_type(a: &ActionDef) -> &str {
    if !a.kind.trim().is_empty() {
        return a.kind.as_str();
    }
    if !a.url.trim().is_empty() {
        "url"
    } else if !a.command.trim().is_empty() {
        "command"
    } else if !a.builtin.trim().is_empty() {
        "builtin"
    } else if !a.prompt.trim().is_empty() {
        "ai"
    } else {
        "js"
    }
}

fn manifest_needs_shell(m: &Manifest) -> bool {
    if m.permissions.shell {
        return true;
    }
    m.actions.iter().any(|a| {
        if a.submenu.is_empty() {
            action_type(a) == "command"
        } else {
            a.submenu.iter().any(|c| action_type(c) == "command")
        }
    })
}

fn validate_manifest(m: &Manifest) -> Result<(), String> {
    if !valid_ext_id(&m.id) {
        return Err(format!("扩展 id 不合法：{:?}（只能字母/数字/点/横杠/下划线，字母数字开头，≤64 位）", m.id));
    }
    if m.name.trim().is_empty() {
        return Err("扩展 name 不能为空".into());
    }
    if m.actions.is_empty() {
        return Err("扩展至少需要一个 actions 动作".into());
    }
    for o in &m.options {
        if o.id.trim().is_empty() {
            return Err("option.id 不能为空".into());
        }
        if !matches!(o.kind.as_str(), "boolean" | "select" | "string" | "secret" | "number") {
            return Err(format!("option {} 的 type 不支持：{}（支持 boolean/select/string/secret/number）", o.id, o.kind));
        }
    }
    for a in &m.actions {
        if a.title.trim().is_empty() {
            return Err("动作 title 不能为空".into());
        }
        if !a.submenu.is_empty() {
            for c in &a.submenu {
                validate_leaf_action(c)?;
            }
        } else {
            validate_leaf_action(a)?;
        }
    }
    Ok(())
}

fn validate_leaf_action(a: &ActionDef) -> Result<(), String> {
    let t = action_type(a);
    match t {
        "url" => {
            if a.url.trim().is_empty() {
                return Err(format!("URL 动作「{}」缺少 url 模板", a.title));
            }
        }
        "js" => {
            if a.script.trim().is_empty() && a.entry.trim().is_empty() {
                // entry may fall back to action id; checked at run time when main.js is read.
            }
        }
        "command" => {
            if a.command.trim().is_empty() {
                return Err(format!("命令动作「{}」缺少 command", a.title));
            }
        }
        "builtin" => {
            if a.builtin.trim().is_empty() {
                return Err(format!("内置动作「{}」缺少 builtin 名称", a.title));
            }
        }
        "ai" => {}
        other => return Err(format!("未知动作 type：{other}（支持 js/url/ai/builtin/command）")),
    }
    if !a.regex.trim().is_empty() {
        Regex::new(&a.regex).map_err(|e| format!("动作「{}」的 regex 无效：{e}", a.title))?;
    }
    Ok(())
}

fn validate_files(m: &Manifest, pkg_dir: &Path) -> Result<(), String> {
    for a in &m.actions {
        let targets: Vec<&ActionDef> = if a.submenu.is_empty() { vec![a] } else { a.submenu.iter().collect() };
        for leaf in targets {
            if action_type(leaf) == "js" && leaf.script.trim().is_empty() {
                let rel = if leaf.script_file.trim().is_empty() { "main.js" } else { leaf.script_file.trim() };
                safe_rel_path(pkg_dir, rel)?;
            }
        }
    }
    Ok(())
}

fn safe_rel_path(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    for comp in p.components() {
        if !matches!(comp, Component::Normal(_) | Component::CurDir) {
            return Err(format!("脚本路径不允许越界：{rel}"));
        }
    }
    if p.extension().and_then(|s| s.to_str()) != Some("js") {
        return Err(format!("外部脚本必须是 .js 文件：{rel}"));
    }
    Ok(base.join(p))
}

/* ==================== State / secrets persistence ==================== */

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtState {
    #[serde(default)]
    enabled: HashMap<String, bool>,
    #[serde(default)]
    values: HashMap<String, HashMap<String, Value>>,
    #[serde(default)]
    sources: HashMap<String, String>,
    #[serde(default)]
    seeded: HashMap<String, String>,
    #[serde(default)]
    order: Vec<String>,
}

type SecretsMap = HashMap<String, HashMap<String, String>>;

struct LoadedExt {
    manifest: Manifest,
    dir: PathBuf,
    enabled: bool,
    rx: HashMap<String, Regex>,
}

struct Manager {
    root: PathBuf,
    state_path: PathBuf,
    secrets_path: PathBuf,
    state: ExtState,
    secrets: SecretsMap,
    cache: Vec<LoadedExt>,
    errors: Vec<(String, String)>,
    fingerprint: u64,
}

static MANAGER: OnceLock<Mutex<Manager>> = OnceLock::new();
static WATCH_STARTED: OnceLock<()> = OnceLock::new();
static STAMP: AtomicU64 = AtomicU64::new(1);

fn next_stamp() -> u64 {
    STAMP.fetch_add(1, Ordering::Relaxed) + now_millis()
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn manager() -> &'static Mutex<Manager> {
    MANAGER.get_or_init(|| {
        let base = state().config_path.parent().map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let root = base.join("extensions");
        let _ = std::fs::create_dir_all(&root);
        let state_path = base.join("extension-state.json");
        let secrets_path = base.join("local").join("secrets.json");
        let state_val: ExtState = std::fs::read_to_string(&state_path).ok()
            .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let secrets_val: SecretsMap = std::fs::read_to_string(&secrets_path).ok()
            .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut m = Manager {
            root,
            state_path,
            secrets_path,
            state: state_val,
            secrets: secrets_val,
            cache: Vec::new(),
            errors: Vec::new(),
            fingerprint: 0,
        };
        m.reload_cache();
        Mutex::new(m)
    })
}

impl Manager {
    fn is_enabled(&self, id: &str) -> bool {
        self.state.enabled.get(id).copied().unwrap_or(true)
    }

    fn save_state(&self) {
        if let Ok(s) = serde_json::to_string_pretty(&self.state) {
            atomic_write(&self.state_path, s.as_bytes());
        }
    }

    fn save_secrets(&self) {
        if let Some(p) = self.secrets_path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.secrets) {
            atomic_write(&self.secrets_path, s.as_bytes());
        }
    }

    fn reload_cache(&mut self) {
        self.cache.clear();
        self.errors.clear();
        let Ok(rd) = std::fs::read_dir(&self.root) else { return };
        let mut dirs: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_dir() && !p.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true))
            .collect();
        dirs.sort();
        for d in dirs {
            let mf_path = d.join("manifest.json");
            if !mf_path.exists() {
                continue;
            }
            let folder = d.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let raw = match std::fs::read_to_string(&mf_path) {
                Ok(s) => s,
                Err(e) => { self.errors.push((folder, format!("读取 manifest.json 失败: {e}"))); continue; }
            };
            let mut m: Manifest = match serde_json::from_str(&raw) {
                Ok(m) => m,
                Err(e) => { self.errors.push((folder, format!("manifest.json 格式错误: {e}"))); continue; }
            };
            normalize_manifest(&mut m);
            if let Err(e) = validate_manifest(&m) {
                self.errors.push((folder, e));
                continue;
            }
            let mut rx_map = HashMap::new();
            for a in &m.actions {
                if !a.regex.trim().is_empty() {
                    if let Ok(r) = Regex::new(&a.regex) { rx_map.insert(a.id.clone(), r); }
                }
                for c in &a.submenu {
                    if !c.regex.trim().is_empty() {
                        if let Ok(r) = Regex::new(&c.regex) { rx_map.insert(c.id.clone(), r); }
                    }
                }
            }
            let enabled = self.is_enabled(&m.id);
            self.cache.push(LoadedExt { manifest: m, dir: d, enabled, rx: rx_map });
        }
        // Apply user-specified order if present, stable for the rest.
        let order = self.state.order.clone();
        self.cache.sort_by(|a, b| {
            let ia = order.iter().position(|x| x == &a.manifest.id).unwrap_or(usize::MAX);
            let ib = order.iter().position(|x| x == &b.manifest.id).unwrap_or(usize::MAX);
            ia.cmp(&ib).then_with(|| a.manifest.id.cmp(&b.manifest.id))
        });
        self.fingerprint = compute_fingerprint(&self.root);
    }
}

fn atomic_write(path: &Path, data: &[u8]) {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let tmp = path.with_extension(format!("tmp{}", now_millis()));
    if std::fs::write(&tmp, data).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::write(path, data);
        }
    } else {
        let _ = std::fs::write(path, data);
    }
}

fn file_mtime_ms(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn compute_fingerprint(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        let mut items: Vec<_> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
        items.sort();
        for d in items {
            if !d.is_dir() { continue; }
            let name = d.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            name.hash(&mut h);
            let mf = d.join("manifest.json");
            if mf.exists() {
                file_mtime_ms(&mf).hash(&mut h);
                std::fs::metadata(&mf).map(|m| m.len()).unwrap_or(0).hash(&mut h);
            }
        }
    }
    h.finish()
}

pub fn init_and_seed() {
    {
        let mut m = manager().lock().unwrap();
        seed_ai_writing(&mut m, false);
        m.reload_cache();
    }
    // Directory watcher: stat-only every 2s, never reads script bodies into RAM.
    if WATCH_STARTED.set(()).is_ok() {
        std::thread::Builder::new().name("ext-watcher".into()).spawn(|| loop {
            std::thread::sleep(Duration::from_secs(2));
            let changed = {
                let mut m = manager().lock().unwrap();
                let fp = compute_fingerprint(&m.root);
                if fp != m.fingerprint {
                    m.reload_cache();
                    true
                } else {
                    false
                }
            };
            if changed {
                let _ = app().emit("extensions-changed", json!({}));
            }
        }).ok();
    }
}

fn seed_ai_writing(m: &mut Manager, force: bool) {
    if !force && m.state.seeded.contains_key("ai-writing") {
        return;
    }
    let dir = m.root.join("ai-writing");
    let mf_path = dir.join("manifest.json");
    if force || !mf_path.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let mut items: Vec<Value> = Vec::new();
        for (id, name, instruction) in crate::config::WRITING_ACTIONS.iter() {
            let prompt = crate::config::writing_action(id)
                .map(|a| a.prompt)
                .unwrap_or_else(|| format!("{instruction}\n\n{{{{text}}}}"));
            items.push(json!({
                "id": id,
                "title": *name,
                "icon": format!("svg:{}", crate::config::writing_icon(id)),
                "type": "ai",
                "prompt": prompt,
                "requirements": ["text"]
            }));
        }
        let mf = json!({
            "id": "ai-writing",
            "name": "AI 写作",
            "version": "1.0.0",
            "icon": "svg:sparkles",
            "description": "内置 AI 写作扩展（润色/纠错/总结/精简/扩写）。可编辑提示词或停用，即时生效。",
            "builtin": true,
            "actions": [{
                "id": "ai-writing-group",
                "title": "AI 写作",
                "icon": "svg:sparkles",
                "submenu": items
            }]
        });
        let pretty = serde_json::to_string_pretty(&mf).unwrap_or_default();
        atomic_write(&mf_path, pretty.as_bytes());
    }
    m.state.seeded.insert("ai-writing".into(), "1.0.0".into());
    m.save_state();
}

/* ==================== Toolbar & execution ==================== */

fn action_icon(a: &ActionDef, fallback: &str) -> String {
    let raw = if a.icon.trim().is_empty() { fallback } else { a.icon.trim() };
    let s = raw.strip_prefix("text:").unwrap_or(raw);
    if s.is_empty() { "•".into() } else { s.to_string() }
}

fn narrow_with_regex(a: &ActionDef, rx: Option<&Regex>, text: &str) -> Option<String> {
    if !a.regex.trim().is_empty() {
        if let Some(r) = rx {
            let caps = r.captures(text)?;
            let m = caps.get(1).or_else(|| caps.get(0))?;
            return Some(m.as_str().to_string());
        } else if let Ok(r) = Regex::new(&a.regex) {
            let caps = r.captures(text)?;
            let m = caps.get(1).or_else(|| caps.get(0))?;
            return Some(m.as_str().to_string());
        } else {
            return None;
        }
    }
    Some(text.to_string())
}

fn requirements_ok(reqs: &[String], s: &str) -> bool {
    for r in reqs {
        match r.as_str() {
            "text" => if s.trim().is_empty() { return false },
            "url" => {
                let t = s.trim();
                if !(t.starts_with("http://") || t.starts_with("https://") || t.starts_with("www.")) { return false; }
            }
            "email" => {
                let t = s.trim();
                if t.contains(char::is_whitespace) || !t.contains('@') || !t.contains('.') { return false; }
            }
            "path" | "file" | "folder" => {
                if !Path::new(s.trim()).exists() { return false; }
            }
            _ => {}
        }
    }
    true
}

fn apps_ok(a: &ActionDef, app_exe: &str) -> bool {
    let lower = app_exe.to_lowercase();
    if a.excluded_apps.iter().any(|x| x.eq_ignore_ascii_case(&lower)) {
        return false;
    }
    if !a.required_apps.is_empty() && !a.required_apps.iter().any(|x| x.eq_ignore_ascii_case(&lower)) {
        return false;
    }
    true
}

fn domains_ok(a: &ActionDef, page_url: &str) -> bool {
    let cur = crate::uia::extract_domain(page_url).unwrap_or_default();
    if !a.excluded_domains.is_empty()
        && !cur.is_empty()
        && a.excluded_domains.iter().any(|r| crate::uia::domain_matches(&cur, r))
    {
        return false;
    }
    if !a.required_domains.is_empty() {
        if cur.is_empty() {
            return false;
        }
        if !a.required_domains.iter().any(|r| crate::uia::domain_matches(&cur, r)) {
            return false;
        }
    }
    true
}

fn leaf_visible(a: &ActionDef, rx: Option<&Regex>, text: &str, app_exe: &str, page_url: &str) -> Option<String> {
    if !apps_ok(a, app_exe) || !domains_ok(a, page_url) { return None; }
    let s = narrow_with_regex(a, rx, text)?;
    if !requirements_ok(&a.requirements, &s) { return None; }
    Some(s)
}

pub fn toolbar_items(text: &str, app_exe: &str, page_url: &str) -> Vec<Value> {
    let m = match manager().lock() {
        Ok(g) => g,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for le in m.cache.iter().filter(|le| le.enabled) {
        let mf = &le.manifest;
        for top in &mf.actions {
            if !apps_ok(top, app_exe) || !domains_ok(top, page_url) { continue; }
            if !top.submenu.is_empty() {
                let mut subs: Vec<Value> = Vec::new();
                for c in &top.submenu {
                    if leaf_visible(c, le.rx.get(&c.id), text, app_exe, page_url).is_some() {
                        subs.push(json!({
                            "id": c.id, "extId": mf.id, "name": c.title,
                            "icon": action_icon(c, &mf.icon)
                        }));
                    }
                }
                if !subs.is_empty() {
                    out.push(json!({
                        "id": top.id, "extId": mf.id, "name": top.title,
                        "icon": action_icon(top, &mf.icon), "submenu": subs
                    }));
                }
            } else if leaf_visible(top, le.rx.get(&top.id), text, app_exe, page_url).is_some() {
                out.push(json!({
                    "id": top.id, "extId": mf.id, "name": top.title,
                    "icon": action_icon(top, &mf.icon)
                }));
            }
        }
    }
    out
}

fn find_action(mf: &Manifest, action_id: &str) -> Option<ActionDef> {
    for a in &mf.actions {
        if a.id == action_id {
            return Some(a.clone());
        }
        for c in &a.submenu {
            if c.id == action_id {
                return Some(c.clone());
            }
        }
    }
    None
}

fn resolve_options(m: &Manager, le: &LoadedExt) -> Value {
    let mut out = serde_json::Map::new();
    let saved = m.state.values.get(&le.manifest.id);
    let sec = m.secrets.get(&le.manifest.id);
    for spec in &le.manifest.options {
        let val = if spec.kind == "secret" {
            sec.and_then(|sm| sm.get(&spec.id))
                .and_then(|hex| hex.strip_prefix("dpapi:"))
                .and_then(from_hex)
                .and_then(|b| dpapi_unprotect(&b).ok())
                .and_then(|b| String::from_utf8(b).ok())
                .filter(|s| !s.is_empty())
                .map(Value::String)
                .or_else(|| spec.default.as_str().map(|s| Value::String(s.to_string())))
                .unwrap_or(Value::String(String::new()))
        } else {
            saved.and_then(|v| v.get(&spec.id)).cloned()
                .filter(|v| !v.is_null())
                .unwrap_or_else(|| default_for_spec(spec))
        };
        out.insert(spec.id.clone(), val);
    }
    Value::Object(out)
}

fn default_for_spec(spec: &OptionSpec) -> Value {
    if !spec.default.is_null() {
        return spec.default.clone();
    }
    match spec.kind.as_str() {
        "boolean" => json!(false),
        "select" => spec.options.first().cloned().map(Value::String).unwrap_or(Value::String(String::new())),
        "number" => json!(0),
        _ => Value::String(String::new()),
    }
}

fn check_builtin_permission(builtin: &str, perms: &Permissions) -> Result<(), String> {
    match builtin {
        "copy" | "append-clipboard" if !perms.clipboard => {
            Err("扩展未开启 clipboard 权限，无法执行剪贴板内置动作".into())
        }
        "open-link" if !perms.open_url => {
            Err("扩展未开启 openUrl 权限，无法执行打开链接内置动作".into())
        }
        "quick-translate" if !perms.network => {
            Err("扩展未开启 network 权限，无法执行快译内置动作".into())
        }
        _ => Ok(()),
    }
}

#[tauri::command]
pub async fn run_extension_action(ext_id: String, action_id: String) -> Result<(), String> {
    crate::diag::log(format!("run_extension_action start ext={ext_id} action={action_id}"));
    let (mf, action, ext_dir, options, rx_cloned) = {
        let m = manager().lock().unwrap();
        let le = m.cache.iter().find(|le| le.manifest.id == ext_id).ok_or("扩展不存在或未加载")?;
        if !le.enabled {
            return Err(format!("扩展「{}」已停用", le.manifest.name));
        }
        let act = find_action(&le.manifest, &action_id).ok_or("扩展动作不存在")?;
        (le.manifest.clone(), act, le.dir.clone(), resolve_options(&m, le), le.rx.get(&action_id).cloned())
    };
    crate::hook::hide_toolbar();
    let full_text = state().pending_text.lock().unwrap().clone().unwrap_or_default();
    let app_exe = state().pending_app.lock().unwrap().clone();
    let page_url = state().pending_url.lock().unwrap().clone();
    let page_domain = crate::uia::extract_domain(&page_url).unwrap_or_default();
    let narrowed = narrow_with_regex(&action, rx_cloned.as_ref(), &full_text).unwrap_or_else(|| full_text.clone());
    let kind = action_type(&action).to_string();
    let title = action.title.clone();

    match kind.as_str() {
        "url" => run_ext_url(&action, &options, &narrowed, &mf.permissions),
        "ai" => {
            if !mf.permissions.network {
                return Err("扩展未开启 network 权限，无法调用 AI 动作".into());
            }
            let prompt = if action.prompt.trim().is_empty() {
                "请简洁回答或处理下面的文本：\n\n{{text}}".to_string()
            } else {
                action.prompt.clone()
            };
            if action.display == "bubble" {
                let text_c = narrowed.clone();
                let model = action.model.clone();
                let provider = action.provider.clone();
                let t2 = title.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    match ext_js::ai_chat_once(&text_c, &prompt, "", &model, &provider, 60000) {
                        Ok(ans) => crate::win::push_bubble(json!({ "title": t2, "text": ans, "pinnable": true, "toast": false })),
                        Err(e) => crate::win::push_bubble(json!({ "title": "", "text": format!("{t2} 失败：{e}"), "pinnable": false, "toast": true })),
                    }
                }).await.map_err(|e| e.to_string())?;
                Ok(())
            } else {
                let act = crate::config::Action {
                    id: format!("ext-{ext_id}-{action_id}"),
                    name: title,
                    icon: action.icon.clone(),
                    kind: "ai".into(),
                    builtin: String::new(),
                    command: String::new(),
                    url: String::new(),
                    args: Vec::new(),
                    provider: action.provider.clone(),
                    model: action.model.clone(),
                    prompt,
                    display: "window".into(),
                    enabled: true,
                };
                crate::ai::open_action(&act, &narrowed)
            }
        }
        "builtin" => {
            check_builtin_permission(&action.builtin, &mf.permissions)?;
            let cfg = state().config.lock().unwrap().clone();
            crate::actions::run_builtin(&action.builtin, &narrowed, &cfg)
        }
        "command" => run_ext_command(&action, &narrowed, mf.permissions.shell),
        "js" => {
            let body = if action.script.trim().is_empty() { None } else { Some(action.script.clone()) };
            let main_code = if body.is_some() {
                None
            } else {
                let rel = if action.script_file.trim().is_empty() { "main.js" } else { action.script_file.trim() };
                let p = safe_rel_path(&ext_dir, rel)?;
                Some(std::fs::read_to_string(&p).map_err(|e| format!("读取 {} 失败：{e}（扩展包内应包含该文件或改用内联 script）", rel))?)
            };
            let entry = if !action.entry.trim().is_empty() { action.entry.clone() } else { action.id.clone() };
            let timeout_ms = mf.timeout_ms;
            let memory_mb = mf.memory_mb;
            let after = if action.after.trim().is_empty() { "show-result".to_string() } else { action.after.clone() };
            let ext_title = format!("{} · {}", mf.name, title);
            let env = Arc::new(ScriptEnv {
                ext_id: mf.id.clone(),
                ext_dir: ext_dir.clone(),
                input: json!({
                    "text": narrowed,
                    "fullText": full_text,
                    "app": app_exe,
                    "url": page_url,
                    "domain": page_domain
                }),
                options,
                permissions: mf.permissions,
                cancel: Arc::new(AtomicBool::new(false)),
                deadline: std::time::Instant::now() + Duration::from_millis(timeout_ms + 2000),
            });
            let b2 = body.clone();
            let m2 = main_code.clone();
            let perms = mf.permissions;
            let r = tauri::async_runtime::spawn_blocking(move || {
                let val = ext_js::execute(env, b2.as_deref(), m2.as_deref(), &entry, timeout_ms, memory_mb)?;
                apply_after(&after, &ext_title, val, &perms)
            }).await.map_err(|e| format!("扩展任务异常: {e}"))?;
            match &r {
                Ok(()) => crate::diag::log(format!("run_extension_action ok ext={ext_id} action={action_id}")),
                Err(e) => crate::diag::log(format!("run_extension_action err ext={ext_id}: {e}")),
            }
            r
        }
        other => Err(format!("未知扩展动作类型: {other}")),
    }
}

fn run_ext_url(action: &ActionDef, options: &Value, text: &str, perms: &Permissions) -> Result<(), String> {
    if !perms.open_url {
        return Err("扩展未开启 openUrl 权限，无法打开网页链接".into());
    }
    let mut tpl = action.url.clone();
    if !tpl.contains("{{text}}") && !tpl.contains("{{raw}}") {
        return Err("URL 模板需包含 {{text}}（URL 编码）或 {{raw}}（原文）".into());
    }
    if let Some(obj) = options.as_object() {
        for (k, v) in obj {
            let vs = value_as_string(v);
            tpl = tpl.replace(&format!("{{{{opt:{k}}}}}"), &crate::actions::urlencode(&vs));
            tpl = tpl.replace(&format!("{{{{optRaw:{k}}}}}"), &vs);
        }
    }
    let direct = tpl.replace("{{text}}", &crate::actions::urlencode(text)).replace("{{raw}}", text);
    if direct.len() > 15000 {
        if !perms.clipboard {
            return Err("文本过长且扩展未开启 clipboard 权限，无法回退复制到剪贴板".into());
        }
        if !crate::clipboard::set_text(text) {
            return Err("文本过长且复制到剪贴板失败".into());
        }
        let clean = tpl.replace("{{text}}", "").replace("{{raw}}", "");
        crate::actions::open_external_url(&clean)?;
        crate::win::push_bubble(json!({ "title": "", "text": "文本较长，已复制到剪贴板，请在网页里粘贴", "pinnable": false, "toast": true }));
        return Ok(());
    }
    crate::actions::open_external_url(&direct)
}

fn value_as_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        other => other.to_string(),
    }
}

fn run_ext_command(action: &ActionDef, text: &str, allow_shell: bool) -> Result<(), String> {
    if !allow_shell {
        return Err("扩展未开启 shell 权限，无法执行本地命令（可在「设置 → 扩展 → 编辑清单」中将 permissions.shell 设为 true）".into());
    }
    use std::os::windows::process::CommandExt;
    let cmd = action.command.replace("{{text}}", text);
    let args: Vec<String> = action.args.iter().map(|a| a.replace("{{text}}", text)).collect();
    std::process::Command::new(&cmd)
        .args(&args)
        .creation_flags(0x08000000)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法启动 {}：{e}", cmd))
}

fn apply_after(after: &str, title: &str, val: Value, perms: &Permissions) -> Result<(), String> {
    if after == "none" || val.is_null() {
        return Ok(());
    }
    let s = value_as_string(&val);
    if s.is_empty() {
        return Ok(());
    }
    match after {
        "paste-result" => {
            if !perms.clipboard {
                return Err("扩展未开启 clipboard 权限，无法执行 paste-result".into());
            }
            crate::clipboard::paste_text(&s)
        }
        "copy-result" => {
            if !perms.clipboard {
                return Err("扩展未开启 clipboard 权限，无法执行 copy-result".into());
            }
            if crate::clipboard::set_text(&s) {
                crate::win::push_bubble(json!({ "title": "", "text": "已复制 ✓", "pinnable": false, "toast": true }));
                Ok(())
            } else {
                Err("复制结果到剪贴板失败".into())
            }
        }
        "preview-result" | "show-result" => {
            crate::win::push_bubble(json!({ "title": title, "text": s, "pinnable": true, "toast": false }));
            Ok(())
        }
        _ => Ok(()),
    }
}

/* ==================== Settings / management commands ==================== */

fn emit_changed() {
    let _ = app().emit("extensions-changed", json!({}));
}

#[tauri::command]
pub fn list_extensions() -> Value {
    let m = manager().lock().unwrap();
    let mut items: Vec<Value> = Vec::new();
    for le in &m.cache {
        let mf = &le.manifest;
        let mut values = serde_json::Map::new();
        let mut secret_set = serde_json::Map::new();
        let mut pub_options: Vec<Value> = Vec::new();
        let saved = m.state.values.get(&mf.id);
        for spec in &mf.options {
            let mut sv = serde_json::to_value(spec).unwrap_or_else(|_| json!({}));
            if spec.kind == "secret" {
                let has = m.secrets.get(&mf.id).and_then(|sm| sm.get(&spec.id))
                    .map(|s| s.len() > 12).unwrap_or(false)
                    || spec.default.as_str().map(|s| !s.is_empty()).unwrap_or(false);
                secret_set.insert(spec.id.clone(), json!(has));
                if let Some(o) = sv.as_object_mut() { o.insert("default".into(), Value::String(String::new())); }
            } else {
                let v = saved.and_then(|map| map.get(&spec.id)).cloned()
                    .filter(|v| !v.is_null()).unwrap_or_else(|| default_for_spec(spec));
                values.insert(spec.id.clone(), v);
            }
            pub_options.push(sv);
        }
        let top_actions: Vec<Value> = mf.actions.iter().map(|a| json!({
            "id": a.id, "title": a.title, "icon": action_icon(a, &mf.icon),
            "hasSubmenu": !a.submenu.is_empty(), "childCount": a.submenu.len(), "type": action_type(a)
        })).collect();
        items.push(json!({
            "id": mf.id, "name": mf.name, "version": mf.version, "icon": mf.icon,
            "description": mf.description, "builtin": mf.builtin, "enabled": le.enabled,
            "dir": le.dir.to_string_lossy(), "invalid": false,
            "options": pub_options, "values": Value::Object(values), "secretSet": Value::Object(secret_set),
            "topActions": top_actions, "permissions": mf.permissions,
            "sourceUrl": m.state.sources.get(&mf.id).cloned().unwrap_or_default(),
            "manifestJson": serde_json::to_string_pretty(&mf).unwrap_or_default(),
            "actionCount": mf.actions.len()
        }));
    }
    for (folder, err) in &m.errors {
        items.push(json!({
            "id": folder, "name": folder, "version": "", "icon": "svg:info",
            "description": "加载失败", "builtin": false, "enabled": false,
            "dir": m.root.join(folder).to_string_lossy(), "invalid": true, "error": err
        }));
    }
    Value::Array(items)
}

pub fn reload_all_from_disk() {
    {
        let mut m = manager().lock().unwrap();
        m.state = std::fs::read_to_string(&m.state_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        m.secrets = std::fs::read_to_string(&m.secrets_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        m.reload_cache();
    }
    emit_changed();
}

#[tauri::command]
pub fn reload_extensions() -> Value {
    {
        let mut m = manager().lock().unwrap();
        m.reload_cache();
    }
    emit_changed();
    list_extensions()
}

#[tauri::command]
pub fn set_extension_enabled(ext_id: String, enabled: bool) -> Result<(), String> {
    {
        let mut m = manager().lock().unwrap();
        m.state.enabled.insert(ext_id, enabled);
        m.save_state();
        m.reload_cache();
    }
    emit_changed();
    Ok(())
}

#[tauri::command]
pub fn save_extension_options(ext_id: String, values: Value) -> Result<(), String> {
    {
        let mut m = manager().lock().unwrap();
        let idx = m.cache.iter().position(|le| le.manifest.id == ext_id).ok_or("扩展不存在")?;
        let specs = m.cache[idx].manifest.options.clone();
        let obj = values.as_object().ok_or("values 必须是对象")?;
        let mut secrets_dirty = false;
        for spec in &specs {
            let Some(v) = obj.get(&spec.id) else { continue };
            if spec.kind == "secret" {
                let s = v.as_str().unwrap_or("");
                if s == "__CLEAR__" {
                    m.secrets.entry(ext_id.clone()).or_default().remove(&spec.id);
                    secrets_dirty = true;
                } else if !s.is_empty() {
                    let enc = dpapi_protect(s.as_bytes()).map_err(|e| format!("密钥加密失败: {e}"))?;
                    m.secrets.entry(ext_id.clone()).or_default()
                        .insert(spec.id.clone(), format!("dpapi:{}", to_hex(&enc)));
                    secrets_dirty = true;
                }
            } else {
                let norm = match spec.kind.as_str() {
                    "boolean" => Value::Bool(v.as_bool().unwrap_or(false)),
                    "number" => v.clone(),
                    _ => Value::String(v.as_str().map(|s| s.to_string()).unwrap_or_else(|| value_as_string(v))),
                };
                m.state.values.entry(ext_id.clone()).or_default().insert(spec.id.clone(), norm);
            }
        }
        m.save_state();
        if secrets_dirty {
            m.save_secrets();
        }
        m.reload_cache();
    }
    emit_changed();
    Ok(())
}

#[tauri::command]
pub fn save_extension_manifest(ext_id: String, manifest_text: String) -> Result<(), String> {
    if manifest_text.len() > 2 * 1024 * 1024 {
        return Err("清单过大（超过 2MB）".into());
    }
    {
        let mut m = manager().lock().unwrap();
        let le = m.cache.iter().find(|le| le.manifest.id == ext_id).ok_or("扩展不存在")?;
        let dir = le.dir.clone();
        let mut nm: Manifest = serde_json::from_str(&manifest_text).map_err(|e| format!("JSON 解析失败：{e}"))?;
        normalize_manifest(&mut nm);
        if nm.id != ext_id {
            return Err(format!("id 必须与当前扩展一致（{}），如需换 id 请新建扩展导入", ext_id));
        }
        validate_manifest(&nm)?;
        let pretty = serde_json::to_string_pretty(&nm).map_err(|e| e.to_string())?;
        atomic_write(&dir.join("manifest.json"), pretty.as_bytes());
        m.reload_cache();
    }
    emit_changed();
    Ok(())
}

#[tauri::command]
pub fn restore_builtin_extensions() -> Result<(), String> {
    {
        let mut m = manager().lock().unwrap();
        seed_ai_writing(&mut m, true);
        m.state.enabled.insert("ai-writing".into(), true);
        m.save_state();
        m.reload_cache();
    }
    emit_changed();
    Ok(())
}

fn install_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

fn commit_package(pkg_root: &Path, source_url: Option<&str>, allow_shell: bool) -> Result<Value, String> {
    let raw = std::fs::read_to_string(pkg_root.join("manifest.json"))
        .map_err(|e| format!("扩展包内找不到可读的 manifest.json：{e}"))?;
    if raw.len() > 2 * 1024 * 1024 {
        return Err("manifest.json 超过 2MB".into());
    }
    let mut manifest: Manifest = serde_json::from_str(&raw).map_err(|e| format!("manifest.json 解析失败：{e}"))?;
    normalize_manifest(&mut manifest);
    validate_manifest(&manifest)?;
    validate_files(&manifest, pkg_root)?;
    if manifest_needs_shell(&manifest) && !allow_shell {
        return Err(format!(
            "SHELL_CONFIRM_REQUIRED:扩展「{}」（{}）申请了本机命令执行（shell / command）权限，可以运行外部程序。\n\n仅在信任该扩展来源时继续安装，是否确认？",
            manifest.name, manifest.id
        ));
    }

    let root = manager().lock().unwrap().root.clone();
    let _ = std::fs::create_dir_all(&root);
    let stamp = next_stamp();
    let new_dir = root.join(format!(".new-{}-{}", manifest.id, stamp));
    let final_dir = root.join(&manifest.id);
    let bak_dir = root.join(format!(".old-{}-{}", manifest.id, stamp));

    copy_pkg_files(pkg_root, &new_dir).map_err(|e| {
        let _ = std::fs::remove_dir_all(&new_dir);
        e
    })?;
    let pretty = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    atomic_write(&new_dir.join("manifest.json"), pretty.as_bytes());
    validate_files(&manifest, &new_dir).map_err(|e| {
        let _ = std::fs::remove_dir_all(&new_dir);
        e
    })?;

    // Preserve per-extension local KV storage across upgrades.
    let mut preserved_data: Option<Vec<u8>> = None;
    if final_dir.exists() {
        if let Ok(b) = std::fs::read(final_dir.join("data.json")) {
            if b.len() <= 256 * 1024 {
                preserved_data = Some(b);
            }
        }
        std::fs::rename(&final_dir, &bak_dir).map_err(|e| {
            let _ = std::fs::remove_dir_all(&new_dir);
            format!("替换旧扩展目录失败：{e}")
        })?;
    }

    if let Err(e) = std::fs::rename(&new_dir, &final_dir) {
        if bak_dir.exists() {
            let _ = std::fs::rename(&bak_dir, &final_dir);
        }
        let _ = std::fs::remove_dir_all(&new_dir);
        return Err(format!("写入扩展目录失败：{e}"));
    }
    if let Some(b) = preserved_data {
        let _ = std::fs::write(final_dir.join("data.json"), b);
    }
    if bak_dir.exists() {
        let _ = std::fs::remove_dir_all(&bak_dir);
    }

    {
        let mut m = manager().lock().unwrap();
        if !m.state.enabled.contains_key(&manifest.id) {
            m.state.enabled.insert(manifest.id.clone(), true);
        }
        if let Some(u) = source_url {
            m.state.sources.insert(manifest.id.clone(), u.to_string());
        }
        m.save_state();
        m.reload_cache();
    }
    emit_changed();
    Ok(json!({ "id": manifest.id, "name": manifest.name, "version": manifest.version }))
}

fn allowed_pkg_file(rel: &Path) -> bool {
    let name = match rel.file_name().and_then(|s| s.to_str()) {
        Some(n) => n.to_lowercase(),
        None => return false,
    };
    if name == "data.json" {
        return false;
    }
    let ext = match rel.extension().and_then(|s| s.to_str()) {
        Some(e) => e.to_lowercase(),
        None => return false,
    };
    matches!(ext.as_str(), "json" | "js" | "svg" | "png" | "ico" | "txt" | "md" | "yaml" | "yml")
}

fn copy_pkg_files(src: &Path, dst: &Path) -> Result<(), String> {
    fn walk(src: &Path, base: &Path, dst: &Path, depth: usize) -> Result<(), String> {
        if depth > 3 {
            return Ok(());
        }
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let p = entry.path();
            let rel = p.strip_prefix(base).map_err(|e| e.to_string())?.to_path_buf();
            if rel.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true) {
                continue;
            }
            if p.is_dir() {
                walk(&p, base, dst, depth + 1)?;
            } else if allowed_pkg_file(&rel) {
                let out = dst.join(&rel);
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::copy(&p, &out).map_err(|e| format!("复制 {} 失败: {e}", rel.display()))?;
            }
        }
        Ok(())
    }
    walk(src, src, dst, 0)
}

#[tauri::command]
pub async fn install_inline_extension(
    manifest: Value,
    main_js: Option<String>,
    allow_shell: Option<bool>,
) -> Result<Value, String> {
    let _guard = install_lock().lock().unwrap();
    let root = manager().lock().unwrap().root.clone();
    let staging = root.join(format!(".staging-inline-{}", next_stamp()));
    let _ = std::fs::create_dir_all(&staging);
    let r = (|| -> Result<Value, String> {
        let s = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        std::fs::write(staging.join("manifest.json"), s).map_err(|e| e.to_string())?;
        if let Some(code) = main_js.as_ref().filter(|c| !c.trim().is_empty()) {
            if code.len() > 1024 * 1024 {
                return Err("main.js 超过 1MB 上限".into());
            }
            std::fs::write(staging.join("main.js"), code).map_err(|e| e.to_string())?;
        }
        commit_package(&staging, None, allow_shell.unwrap_or(false))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    r
}

fn prepare_and_commit(
    src_root: &Path,
    source_url: Option<&str>,
    allow_shell: bool,
    allow_convert: bool,
) -> Result<Value, String> {
    if let Ok(pkg_root) = locate_manifest_root(src_root) {
        return commit_package(&pkg_root, source_url, allow_shell);
    }
    let Some((foreign_dir, cfg_path)) = crate::ext_convert::locate_foreign_config(src_root)? else {
        return Err("未找到 manifest.json，也未找到可转换的 MioClip / PopClip 配置文件（Config.yaml / Config.json）".into());
    };
    let conv = crate::ext_convert::convert_foreign_package(&foreign_dir, &cfg_path)?;
    if !allow_convert {
        let mut prompt = format!(
            "检测到 {} 扩展「{}」（共 {} 个动作）。\n\n",
            conv.source_format,
            conv.manifest.name,
            conv.manifest.actions.len()
        );
        if conv.losses.is_empty() {
            prompt.push_str("✓ 兼容检查通过，可完整无损转换为 ClipLens 扩展。\n\n是否继续转换并安装？");
        } else {
            prompt.push_str("⚠ 可转换为 ClipLens 扩展，但存在以下损失或降级：\n");
            for (i, l) in conv.losses.iter().enumerate() {
                prompt.push_str(&format!("{}. {}\n", i + 1, l));
            }
            prompt.push_str("\n是否仍继续转换并安装？");
        }
        return Err(format!("CONVERT_CONFIRM_REQUIRED:{prompt}"));
    }
    let root = manager().lock().unwrap().root.clone();
    let staging = root.join(format!(".staging-conv-{}", next_stamp()));
    let _ = std::fs::create_dir_all(&staging);
    let r = (|| -> Result<Value, String> {
        let pretty = serde_json::to_string_pretty(&conv.manifest).map_err(|e| e.to_string())?;
        std::fs::write(staging.join("manifest.json"), pretty).map_err(|e| e.to_string())?;
        let mut res = commit_package(&staging, source_url, allow_shell)?;
        if let Some(obj) = res.as_object_mut() {
            obj.insert("convertedFrom".into(), json!(conv.source_format));
            obj.insert("losses".into(), json!(conv.losses));
        }
        Ok(res)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    r
}

#[tauri::command]
pub async fn import_extension_folder(
    path: String,
    allow_shell: Option<bool>,
    allow_convert: Option<bool>,
) -> Result<Value, String> {
    let _guard = install_lock().lock().unwrap();
    let src = PathBuf::from(path.trim());
    if !src.is_dir() {
        return Err("文件夹路径不存在或不是目录".into());
    }
    prepare_and_commit(&src, None, allow_shell.unwrap_or(false), allow_convert.unwrap_or(false))
}

fn locate_manifest_root(start: &Path) -> Result<PathBuf, String> {
    if start.join("manifest.json").is_file() {
        return Ok(start.to_path_buf());
    }
    fn scan(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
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
                    if p.join("manifest.json").is_file() {
                        found.push(p.clone());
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
        1 => Ok(found.pop().unwrap()),
        0 => Err("未在文件夹（含子目录）中找到 manifest.json".into()),
        _ => Err("找到多个 manifest.json，请直接选择某一个具体扩展文件夹".into()),
    }
}

#[tauri::command]
pub async fn import_extension_zip(
    path: String,
    allow_shell: Option<bool>,
    allow_convert: Option<bool>,
) -> Result<Value, String> {
    let _guard = install_lock().lock().unwrap();
    let bytes = std::fs::read(path.trim()).map_err(|e| format!("读取压缩包失败：{e}"))?;
    install_zip_bytes(&bytes, None, allow_shell.unwrap_or(false), allow_convert.unwrap_or(false))
}

fn install_zip_bytes(
    bytes: &[u8],
    source_url: Option<&str>,
    allow_shell: bool,
    allow_convert: bool,
) -> Result<Value, String> {
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("压缩包超过 20MB 上限".into());
    }
    let root = manager().lock().unwrap().root.clone();
    let staging = root.join(format!(".staging-zip-{}", next_stamp()));
    let _ = std::fs::create_dir_all(&staging);
    let r = (|| -> Result<Value, String> {
        extract_zip(bytes, &staging)?;
        prepare_and_commit(&staging, source_url, allow_shell, allow_convert)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    r
}

fn extract_zip(bytes: &[u8], dest: &Path) -> Result<(), String> {
    const MAX_ENTRY_BYTES: u64 = 5 * 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
    let cur = std::io::Cursor::new(bytes.to_vec());
    let mut zip = zip::ZipArchive::new(cur).map_err(|e| format!("无效的 zip 压缩包：{e}"))?;
    if zip.len() == 0 {
        return Err("压缩包为空".into());
    }
    if zip.len() > 200 {
        return Err("压缩包内文件数超过 200 上限".into());
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| format!("读取压缩条目失败：{e}"))?;
        if entry.unix_mode().map(|m| (m & 0o170000) == 0o120000).unwrap_or(false) {
            return Err("压缩包包含符号链接，已拒绝安装".into());
        }
        let enclosed = entry.enclosed_name().ok_or("压缩包包含非法路径（含 .. 或绝对路径），已拒绝")?;
        for c in enclosed.components() {
            if matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
                return Err("压缩包路径越界，已拒绝".into());
            }
        }
        if entry.is_dir() {
            continue;
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(format!("压缩包内单个文件超过 5MB：{}", enclosed.display()));
        }
        if !allowed_pkg_file(&enclosed) {
            continue;
        }
        let out = dest.join(&enclosed);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        let mut limited = entry.take(MAX_ENTRY_BYTES + 1);
        let written = std::io::copy(&mut limited, &mut file).map_err(|e| format!("解压文件失败：{e}"))?;
        if written > MAX_ENTRY_BYTES {
            return Err(format!("压缩包内单个文件实际解压超过 5MB：{}", enclosed.display()));
        }
        total = total.saturating_add(written);
        if total > MAX_TOTAL_BYTES {
            return Err("压缩包解压总大小超过 50MB 上限".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn install_extension_url(
    url: String,
    allow_shell: Option<bool>,
    allow_convert: Option<bool>,
) -> Result<Value, String> {
    let _guard = install_lock().lock().unwrap();
    install_url_inner(url.trim(), true, allow_shell.unwrap_or(false), allow_convert.unwrap_or(false))
}

fn install_url_inner(
    url: &str,
    record_source: bool,
    allow_shell: bool,
    allow_convert: bool,
) -> Result<Value, String> {
    if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost")) {
        return Err("远程安装仅支持 https:// 地址（本机调试可用 127.0.0.1）".into());
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(url).send().map_err(|e| format!("下载失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载返回 HTTP {}", resp.status()));
    }
    let mut bytes = Vec::new();
    resp.take(20 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e| format!("读取下载内容失败：{e}"))?;
    if bytes.len() > 20 * 1024 * 1024 {
        return Err("下载文件超过 20MB 上限".into());
    }
    let _ = record_source;
    install_zip_bytes(&bytes, Some(url), allow_shell, allow_convert)
}

#[tauri::command]
pub async fn update_extension_source(
    ext_id: String,
    allow_shell: Option<bool>,
    allow_convert: Option<bool>,
) -> Result<Value, String> {
    let url = {
        let m = manager().lock().unwrap();
        m.state.sources.get(&ext_id).cloned().ok_or("该扩展没有记录远程来源地址（仅通过 URL 安装的扩展支持一键更新）")?
    };
    let _guard = install_lock().lock().unwrap();
    install_url_inner(&url, true, allow_shell.unwrap_or(false), allow_convert.unwrap_or(false))
}

#[tauri::command]
pub fn delete_extension(ext_id: String) -> Result<(), String> {
    if !valid_ext_id(&ext_id) {
        return Err("扩展 id 不合法".into());
    }
    {
        let mut m = manager().lock().unwrap();
        let target = m.root.join(&ext_id);
        if target.parent() != Some(m.root.as_path()) {
            return Err("路径越界，拒绝删除".into());
        }
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(|e| format!("删除失败：{e}"))?;
        }
        m.state.enabled.remove(&ext_id);
        m.state.values.remove(&ext_id);
        m.secrets.remove(&ext_id);
        m.save_state();
        m.save_secrets();
        m.reload_cache();
    }
    emit_changed();
    Ok(())
}

#[tauri::command]
pub fn export_extension(ext_id: String, dest_dir: String) -> Result<String, String> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    if !valid_ext_id(&ext_id) {
        return Err("扩展 id 不合法".into());
    }
    let src_dir = {
        let m = manager().lock().unwrap();
        let le = m.cache.iter().find(|le| le.manifest.id == ext_id).ok_or("扩展不存在")?;
        le.dir.clone()
    };
    let dest = if dest_dir.trim().is_empty() {
        PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Downloads")
    } else {
        PathBuf::from(dest_dir.trim())
    };
    std::fs::create_dir_all(&dest).map_err(|e| format!("无法创建导出目录：{e}"))?;
    let name = format!("{}.clipext", ext_id);
    let file_path = dest.join(&name);
    let file = std::fs::File::create(&file_path).map_err(|e| format!("无法写入导出文件：{e}"))?;
    let mut zw = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut files: Vec<PathBuf> = Vec::new();
    fn collect(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.filter_map(|x| x.ok()) {
                let p = e.path();
                let rel = p.strip_prefix(d).unwrap_or(&p).to_path_buf();
                if rel.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true) { continue; }
                if p.is_dir() { collect(&p, out); }
                else if allowed_pkg_file(&rel) || rel.to_string_lossy() == "data.json" {
                    if rel.file_name().map(|n| n.to_string_lossy() != "data.json").unwrap_or(true) {
                        out.push(p);
                    }
                }
            }
        }
    }
    collect(&src_dir, &mut files);
    for p in files {
        let rel = p.strip_prefix(&src_dir).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        let data = std::fs::read(&p).map_err(|e| e.to_string())?;
        zw.start_file(rel, opts).map_err(|e| format!("写入压缩条目失败：{e}"))?;
        zw.write_all(&data).map_err(|e| e.to_string())?;
    }
    zw.finish().map_err(|e| format!("完成压缩失败：{e}"))?;
    Ok(file_path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn open_extensions_folder() -> Result<(), String> {
    let p = manager().lock().unwrap().root.clone();
    let _ = std::fs::create_dir_all(&p);
    ext_js::open_local_path(&p.to_string_lossy())
}

#[tauri::command]
pub fn open_extension_folder(ext_id: String) -> Result<(), String> {
    if !valid_ext_id(&ext_id) {
        return Err("扩展 id 不合法".into());
    }
    let p = manager().lock().unwrap().root.join(ext_id);
    if !p.exists() {
        return Err("扩展文件夹不存在".into());
    }
    ext_js::open_local_path(&p.to_string_lossy())
}

/* ==================== AI extension generator & QuickJS dry-run ==================== */

fn extract_json_object(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Ok(v);
        }
    }
    // Strip markdown code fence if wrapped in ```json ... ```
    let mut candidate = trimmed;
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body = after.split_once('\n').map(|(_, b)| b).unwrap_or(after);
        if let Some(end) = body.rfind("```") {
            candidate = body[..end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(candidate) {
                if v.is_object() {
                    return Ok(v);
                }
            }
        }
    }
    // Fallback: slice from first '{' to last '}'
    if let (Some(l), Some(r)) = (candidate.find('{'), candidate.rfind('}')) {
        if r > l {
            if let Ok(v) = serde_json::from_str::<Value>(&candidate[l..=r]) {
                if v.is_object() {
                    return Ok(v);
                }
            }
        }
    }
    Err("AI 返回内容中未找到合法 JSON 对象，请重试或手动调整提示词".into())
}

fn first_leaf_action(mf: &Manifest, action_id: Option<&str>) -> Option<ActionDef> {
    if let Some(id) = action_id.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if let Some(a) = find_action(mf, id) {
            if a.submenu.is_empty() {
                return Some(a);
            }
            if let Some(c) = a.submenu.first() {
                return Some(c.clone());
            }
        }
    }
    for a in &mf.actions {
        if a.submenu.is_empty() {
            return Some(a.clone());
        }
        if let Some(c) = a.submenu.first() {
            return Some(c.clone());
        }
    }
    None
}

fn default_options_for_manifest(mf: &Manifest) -> Value {
    let mut out = serde_json::Map::new();
    for spec in &mf.options {
        out.insert(spec.id.clone(), default_for_spec(spec));
    }
    Value::Object(out)
}

#[tauri::command]
pub async fn test_run_extension(
    manifest: Value,
    main_js: Option<String>,
    sample_text: String,
    action_id: Option<String>,
) -> Result<Value, String> {
    let mut mf: Manifest = serde_json::from_value(manifest).map_err(|e| format!("manifest.json 格式错误：{e}"))?;
    normalize_manifest(&mut mf);
    validate_manifest(&mf)?;
    let act = first_leaf_action(&mf, action_id.as_deref()).ok_or("扩展中没有可执行的动作")?;
    let kind = action_type(&act).to_string();
    let options = default_options_for_manifest(&mf);
    let narrowed = narrow_with_regex(&act, None, &sample_text).unwrap_or_else(|| sample_text.clone());

    match kind.as_str() {
        "js" => {
            let body = if act.script.trim().is_empty() { None } else { Some(act.script.clone()) };
            let main_code = if body.is_some() {
                None
            } else {
                let code = main_js.unwrap_or_default();
                if code.trim().is_empty() {
                    return Err("该动作没有内联 script，请在「外置脚本 main.js」框中填写脚本".into());
                }
                Some(code)
            };
            let entry = if !act.entry.trim().is_empty() { act.entry.clone() } else { act.id.clone() };
            let mut perms = mf.permissions;
            // Dry-run sandbox always disables shell for safety.
            perms.shell = false;
            let tmp_dir = std::env::temp_dir().join(format!("cliplens-dryrun-{}", next_stamp()));
            let _ = std::fs::create_dir_all(&tmp_dir);
            let env = Arc::new(ScriptEnv {
                ext_id: mf.id.clone(),
                ext_dir: tmp_dir.clone(),
                input: json!({
                    "text": narrowed,
                    "fullText": sample_text,
                    "app": "dryrun.exe",
                    "url": "https://example.com/",
                    "domain": "example.com"
                }),
                options,
                permissions: perms,
                cancel: Arc::new(AtomicBool::new(false)),
                deadline: std::time::Instant::now() + Duration::from_millis(mf.timeout_ms + 2000),
            });
            let timeout_ms = mf.timeout_ms;
            let memory_mb = mf.memory_mb;
            let act_title = act.title.clone();
            let res = tauri::async_runtime::spawn_blocking(move || {
                let r = ext_js::execute_with_logs(env, body.as_deref(), main_code.as_deref(), &entry, timeout_ms, memory_mb);
                let _ = std::fs::remove_dir_all(&tmp_dir);
                r
            })
            .await
            .map_err(|e| format!("试跑任务异常: {e}"))?;

            match res {
                Ok(out) => Ok(json!({
                    "ok": true,
                    "actionTitle": act_title,
                    "actionType": "js",
                    "output": value_as_string(&out.value),
                    "logs": out.logs,
                    "elapsedMs": out.elapsed_ms,
                })),
                Err(err) => Ok(json!({
                    "ok": false,
                    "actionTitle": act_title,
                    "actionType": "js",
                    "error": err.message,
                    "logs": err.logs,
                    "elapsedMs": err.elapsed_ms,
                })),
            }
        }
        "url" => {
            let mut tpl = act.url.clone();
            if let Some(obj) = options.as_object() {
                for (k, v) in obj {
                    let vs = value_as_string(v);
                    tpl = tpl.replace(&format!("{{{{opt:{k}}}}}"), &crate::actions::urlencode(&vs));
                    tpl = tpl.replace(&format!("{{{{optRaw:{k}}}}}"), &vs);
                }
            }
            let resolved = tpl.replace("{{text}}", &crate::actions::urlencode(&narrowed)).replace("{{raw}}", &narrowed);
            Ok(json!({
                "ok": true,
                "actionTitle": act.title,
                "actionType": "url",
                "output": format!("预览打开链接：\n{resolved}"),
                "logs": [],
                "elapsedMs": 0
            }))
        }
        "ai" => {
            let prompt = if act.prompt.trim().is_empty() {
                "请简洁回答或处理下面的文本：\n\n{{text}}".to_string()
            } else {
                act.prompt.clone()
            };
            let model = act.model.clone();
            let provider = act.provider.clone();
            let act_title = act.title.clone();
            let started = std::time::Instant::now();
            let ans = tauri::async_runtime::spawn_blocking(move || {
                ext_js::ai_chat_once(&narrowed, &prompt, "", &model, &provider, 60_000)
            })
            .await
            .map_err(|e| format!("AI 试跑任务异常: {e}"))?;
            let elapsed = started.elapsed().as_millis() as u64;
            match ans {
                Ok(text) => Ok(json!({
                    "ok": true,
                    "actionTitle": act_title,
                    "actionType": "ai",
                    "output": text,
                    "logs": [],
                    "elapsedMs": elapsed
                })),
                Err(e) => Ok(json!({
                    "ok": false,
                    "actionTitle": act_title,
                    "actionType": "ai",
                    "error": e,
                    "logs": [],
                    "elapsedMs": elapsed
                })),
            }
        }
        other => Ok(json!({
            "ok": true,
            "actionTitle": act.title,
            "actionType": other,
            "output": format!("动作类型 {other} 校验通过（试跑仅对 js / url / ai 动作执行输出预览）。"),
            "logs": [],
            "elapsedMs": 0
        })),
    }
}

#[tauri::command]
pub async fn generate_extension_with_ai(requirement: String, guide: String) -> Result<Value, String> {
    let req = requirement.trim().to_string();
    if req.is_empty() {
        return Err("请先输入你想做的扩展功能描述".into());
    }
    let system = format!(
        "{guide}\n\n\
         【严格输出格式要求】\n\
         你必须只输出一个合法 JSON 对象，不要附加任何解释或 Markdown 围栏，结构如下：\n\
         {{\"manifest\": {{ ...完整的 manifest.json 对象... }}, \"mainJs\": \"可选的 main.js 代码，如果动作都用内联 script 则留空字符串\"}}\n\
         确保：\n\
         1. manifest.id 仅含小写字母/数字/横杠；\n\
         2. 优先用内联 script（同步写法，严禁 async/await 或 Promise）；\n\
         3. 非必要不开启 permissions.shell。"
    );
    let user_prompt = format!("请为我生成一个 ClipLens 扩展，需求如下：\n{req}");

    let raw = tauri::async_runtime::spawn_blocking(move || {
        ext_js::ai_chat_once("", &user_prompt, &system, "", "", 90_000)
    })
    .await
    .map_err(|e| format!("AI 生成任务异常：{e}"))??;

    let obj = extract_json_object(&raw)?;
    let (mf_val, main_js) = if let Some(m) = obj.get("manifest") {
        (
            m.clone(),
            obj.get("mainJs").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        )
    } else {
        // Tolerate AI returning manifest object directly.
        (obj, String::new())
    };
    let mut mf: Manifest = serde_json::from_value(mf_val)
        .map_err(|e| format!("AI 生成的 manifest 结构不合法：{e}"))?;
    normalize_manifest(&mut mf);
    validate_manifest(&mf)?;
    let manifest_json = serde_json::to_string_pretty(&mf).map_err(|e| e.to_string())?;
    Ok(json!({
        "manifest": mf,
        "manifestJson": manifest_json,
        "mainJs": main_js,
    }))
}

/* ==================== DPAPI ==================== */

pub(crate) fn encrypt_secret(plain: &str) -> Result<String, String> {
    if plain.is_empty() || plain.starts_with("dpapi:") {
        return Ok(plain.to_string());
    }
    let enc = dpapi_protect(plain.as_bytes())?;
    Ok(format!("dpapi:{}", to_hex(&enc)))
}

pub(crate) fn decrypt_secret(stored: &str) -> String {
    if let Some(hex) = stored.strip_prefix("dpapi:") {
        if let Some(bytes) = from_hex(hex) {
            if let Ok(plain) = dpapi_unprotect(&bytes) {
                if let Ok(s) = String::from_utf8(plain) {
                    return s;
                }
            }
        }
        return String::new();
    }
    stored.to_string()
}

fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let inp = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
        let ok = CryptProtectData(
            &inp, std::ptr::null(), std::ptr::null(), std::ptr::null(),
            std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out,
        );
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        windows_sys::Win32::Foundation::LocalFree(out.pbData as _);
        Ok(bytes)
    }
}

fn dpapi_unprotect(enc: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let inp = CRYPT_INTEGER_BLOB { cbData: enc.len() as u32, pbData: enc.as_ptr() as *mut u8 };
        let ok = CryptUnprotectData(
            &inp, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(),
            std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out,
        );
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        windows_sys::Win32::Foundation::LocalFree(out.pbData as _);
        Ok(bytes)
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    let val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    for i in (0..s.len()).step_by(2) {
        out.push((val(b[i])? << 4) | val(b[i + 1])?);
    }
    Some(out)
}

/* ==================== Unit tests ==================== */

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> Manifest {
        let mut m: Manifest = serde_json::from_value(json!({
            "id": "demo-ext",
            "name": "示例",
            "options": [{ "id": "sep", "label": "分隔符", "type": "select", "options": [" ", ","], "default": " " }],
            "actions": [
                { "id": "upper", "title": "大写", "type": "js", "script": "return input.text.toUpperCase();", "requirements": ["text"] },
                { "id": "urlgrp", "title": "搜索", "submenu": [
                    { "id": "bd", "title": "百度", "type": "url", "url": "https://www.baidu.com/s?wd={{text}}", "requirements": ["text"] }
                ] },
                { "id": "only-link", "title": "链接", "type": "js", "script": "return input.text;", "requirements": ["url"], "regex": "https?://\\S+" }
            ]
        })).unwrap();
        normalize_manifest(&mut m);
        m
    }

    #[test]
    fn manifest_validation_and_regex_narrowing() {
        let m = sample_manifest();
        assert!(validate_manifest(&m).is_ok());
        let link = &m.actions[2];
        assert_eq!(narrow_with_regex(link, None, "看这个 https://example.com/a 很好"), Some("https://example.com/a".into()));
        assert_eq!(narrow_with_regex(link, None, "没有网址"), None);
        assert!(validate_leaf_action(&m.actions[1].submenu[0]).is_ok());
    }

    #[test]
    fn invalid_ids_and_regex_rejected() {
        for bad in ["..", "../evil", ".hidden", "a/b", ""] {
            assert!(!valid_ext_id(bad), "{bad} should be rejected");
        }
        assert!(valid_ext_id("com.demo.tool-1"));
        let mut m = sample_manifest();
        m.actions[0].regex = "(".into();
        assert!(validate_manifest(&m).is_err());
    }

    #[test]
    fn dpapi_roundtrip_encrypts_and_recovers() {
        let plain = b"sk-test-123456-secret";
        let enc = dpapi_protect(plain).unwrap();
        assert_ne!(&enc[..], &plain[..]);
        assert!(to_hex(&enc).starts_with("01"));
        let dec = dpapi_unprotect(&enc).unwrap();
        assert_eq!(dec, plain);
    }

    #[test]
    fn safe_rel_path_blocks_traversal_and_non_js() {
        let base = Path::new("C:/base");
        assert!(safe_rel_path(base, "main.js").is_ok());
        assert!(safe_rel_path(base, "sub/a.js").is_ok());
        assert!(safe_rel_path(base, "../evil.js").is_err());
        assert!(safe_rel_path(base, "run.exe").is_err());
    }

    #[test]
    fn command_action_requires_shell_permission() {
        let mut m: Manifest = serde_json::from_value(json!({
            "id": "cmd-test",
            "name": "Cmd Test",
            "actions": [
                { "id": "run", "title": "运行", "type": "command", "command": "notepad.exe", "args": ["{{text}}"] }
            ]
        })).unwrap();
        normalize_manifest(&mut m);
        assert!(manifest_needs_shell(&m));
        assert!(!m.permissions.shell);
        assert!(run_ext_command(&m.actions[0], "hi", m.permissions.shell).is_err());
    }

    #[test]
    fn builtin_url_and_after_actions_respect_permissions() {
        let none = Permissions { network: false, clipboard: false, open_url: false, shell: false };
        assert!(check_builtin_permission("copy", &none).is_err());
        assert!(check_builtin_permission("append-clipboard", &none).is_err());
        assert!(check_builtin_permission("open-link", &none).is_err());
        assert!(check_builtin_permission("quick-translate", &none).is_err());
        assert!(check_builtin_permission("char-count", &none).is_ok());
        assert!(check_builtin_permission("memo", &none).is_ok());

        let url_act: ActionDef = serde_json::from_value(json!({
            "id": "u", "title": "U", "type": "url", "url": "https://example.com/?q={{text}}"
        })).unwrap();
        assert!(run_ext_url(&url_act, &json!({}), "hi", &none).is_err());
        assert!(apply_after("copy-result", "T", json!("hi"), &none).is_err());
        assert!(apply_after("paste-result", "T", json!("hi"), &none).is_err());
    }

    #[test]
    fn domain_rules_and_json_extractor_work() {
        let mut act: ActionDef = serde_json::from_value(json!({
            "id": "gh", "title": "GH", "type": "url",
            "url": "https://deepwiki.com/{{text}}",
            "requiredDomains": ["github.com"],
            "excludedDomains": ["gist.github.com"]
        })).unwrap();
        assert!(domains_ok(&act, "https://github.com/tauri-apps/tauri"));
        assert!(!domains_ok(&act, "https://gist.github.com/abc"));
        assert!(!domains_ok(&act, "https://example.com/"));
        assert!(!domains_ok(&act, ""));
        act.required_domains.clear();
        assert!(domains_ok(&act, ""));

        let wrapped = "这里是结果：\n```json\n{\"manifest\":{\"id\":\"demo\",\"name\":\"Demo\"}}\n```";
        let v = extract_json_object(wrapped).unwrap();
        assert_eq!(v["manifest"]["id"], "demo");
    }
}
