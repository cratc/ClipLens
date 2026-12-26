//! 配置手动导出 / 导入（单个 zip 包）。
//!
//! 安全边界：
//! - 导出包绝不包含 API Key、百度密钥、`local/secrets.json`（扩展 secret DPAPI 密文）与 `data.json`；
//! - `config.json` 中的 `providers[].apiKey` 与 `settings.baiduSecret` 一律清空；
//! - 导入只接受白名单相对路径（`config.json` / `extension-state.json` / `extensions/...`），
//!   拒绝 `..`、绝对路径、盘符与符号链接，防路径穿越；
//! - 写入前把本机现有配置与扩展完整备份到 `%APPDATA%\ClipLens\backups\pre-import-<时间戳>\`；
//! - 包内为空的密钥字段自动沿用本机现有值，避免「导入一次备份把自己本机的 Key 抹掉」。

use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use tauri::{Emitter, Manager};

use crate::config::Config;
use crate::state;

const MANIFEST_NAME: &str = "backup-manifest.json";
const MAX_ENTRIES: usize = 1000;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/* ==================== 纯逻辑（可单测） ==================== */

pub(crate) fn sanitize_config_json(v: &mut serde_json::Value) {
    if let Some(provs) = v.get_mut("providers").and_then(|p| p.as_array_mut()) {
        for p in provs {
            if let Some(obj) = p.as_object_mut() {
                obj.insert("apiKey".into(), serde_json::Value::String(String::new()));
                if obj.contains_key("api_key") {
                    obj.insert("api_key".into(), serde_json::Value::String(String::new()));
                }
            }
        }
    }
    if let Some(s) = v.get_mut("settings").and_then(|s| s.as_object_mut()) {
        s.insert("baiduSecret".into(), serde_json::Value::String(String::new()));
        if s.contains_key("baidu_secret") {
            s.insert("baidu_secret".into(), serde_json::Value::String(String::new()));
        }
    }
}

/// 导入时：包内被清空的密钥，沿用本机已有的值（按 provider.id 优先、baseUrl 兜底匹配）。
pub(crate) fn preserve_local_secrets(imported: &mut Config, local: &Config) {
    for p in &mut imported.providers {
        if p.api_key.trim().is_empty() {
            if let Some(lp) = local
                .providers
                .iter()
                .find(|lp| lp.id == p.id && !lp.api_key.trim().is_empty())
                .or_else(|| {
                    local.providers.iter().find(|lp| {
                        lp.base_url.trim().eq_ignore_ascii_case(p.base_url.trim())
                            && !lp.api_key.trim().is_empty()
                    })
                })
            {
                p.api_key = lp.api_key.clone();
            }
        }
    }
    if imported.settings.baidu_secret.trim().is_empty() && !local.settings.baidu_secret.trim().is_empty() {
        imported.settings.baidu_secret = local.settings.baidu_secret.clone();
    }
    if imported.settings.baidu_app_id.trim().is_empty() && !local.settings.baidu_app_id.trim().is_empty() {
        imported.settings.baidu_app_id = local.settings.baidu_app_id.clone();
    }
}

fn is_allowed_ext_rel(rel: &Path) -> bool {
    for c in rel.components() {
        if let Component::Normal(s) = c {
            if s.to_string_lossy().starts_with('.') {
                return false;
            }
        }
    }
    let Some(name) = rel.file_name().and_then(|s| s.to_str()) else { return false };
    if name.eq_ignore_ascii_case("data.json") {
        return false;
    }
    let ext = rel.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    matches!(ext.as_str(), "json" | "js" | "svg" | "png" | "ico" | "txt" | "md")
}

fn safe_entry_path(raw: &str) -> Result<Option<PathBuf>, String> {
    if raw.contains('\0') || raw.starts_with('/') || raw.starts_with('\\') || raw.contains('\\') {
        return Err(format!("压缩包含非法路径：{raw}"));
    }
    if raw.split('/').next().unwrap_or("").contains(':') {
        return Err(format!("压缩包含盘符路径：{raw}"));
    }
    let p = Path::new(raw);
    for c in p.components() {
        if !matches!(c, Component::Normal(_)) {
            return Err(format!("压缩包路径越界：{raw}"));
        }
    }
    let comps: Vec<String> = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let allowed = match comps.as_slice() {
        [one] => one == MANIFEST_NAME || one == "config.json" || one == "extension-state.json",
        [first, rest @ ..] if first == "extensions" => {
            let rel: PathBuf = rest.iter().collect();
            rest.len() >= 1 && is_allowed_ext_rel(&rel)
        }
        _ => false,
    };
    if allowed { Ok(Some(p.to_path_buf())) } else { Ok(None) }
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("importtmp");
    std::fs::write(&tmp, data).map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(&name);
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else {
            std::fs::copy(&sp, &dp).map_err(|e| format!("备份文件 {} 失败：{e}", sp.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn build_backup_zip<W: Write + Seek>(
    out: W,
    cfg_dir: &Path,
) -> Result<usize, String> {
    use zip::write::SimpleFileOptions;

    let cfg_raw = std::fs::read_to_string(cfg_dir.join("config.json"))
        .map_err(|e| format!("读取本机 config.json 失败：{e}"))?;
    let mut cfg_val: serde_json::Value =
        serde_json::from_str(&cfg_raw).map_err(|e| format!("config.json 解析失败：{e}"))?;
    sanitize_config_json(&mut cfg_val);
    let cfg_clean = serde_json::to_vec_pretty(&cfg_val).map_err(|e| e.to_string())?;

    let manifest = serde_json::to_vec_pretty(&serde_json::json!({
        "app": "ClipLens",
        "formatVersion": 1,
        "appVersion": env!("CARGO_PKG_VERSION"),
        "note": "API Key、百度密钥与扩展 Token 均未包含，请在目标机器设置中填写。"
    }))
    .map_err(|e| e.to_string())?;

    let mut zw = zip::ZipWriter::new(out);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut count = 0usize;

    zw.start_file(MANIFEST_NAME, opts).map_err(|e| e.to_string())?;
    zw.write_all(&manifest).map_err(|e| e.to_string())?;
    count += 1;

    zw.start_file("config.json", opts).map_err(|e| e.to_string())?;
    zw.write_all(&cfg_clean).map_err(|e| e.to_string())?;
    count += 1;

    let state_p = cfg_dir.join("extension-state.json");
    if state_p.is_file() {
        let data = std::fs::read(&state_p).map_err(|e| e.to_string())?;
        zw.start_file("extension-state.json", opts).map_err(|e| e.to_string())?;
        zw.write_all(&data).map_err(|e| e.to_string())?;
        count += 1;
    }

    // 收集扩展目录文件（仅源码与白名单资源，不含 data.json / 隐藏目录）
    let ext_root = cfg_dir.join("extensions");
    let mut files: Vec<PathBuf> = Vec::new();
    if ext_root.is_dir() {
        for dir_e in std::fs::read_dir(&ext_root).map_err(|e| e.to_string())? {
            let dp = dir_e.map_err(|e| e.to_string())?.path();
            let Some(fname) = dp.file_name().map(|s| s.to_string_lossy().to_string()) else { continue };
            if !dp.is_dir() || fname.starts_with('.') {
                continue;
            }
            collect_ext_files(&ext_root, &dp, &mut files);
        }
    }
    files.sort();
    for f in files {
        let rel = f.strip_prefix(cfg_dir).map_err(|e| e.to_string())?;
        let name = rel.to_string_lossy().replace('\\', "/");
        let data = std::fs::read(&f).map_err(|e| e.to_string())?;
        zw.start_file(name, opts).map_err(|e| e.to_string())?;
        zw.write_all(&data).map_err(|e| e.to_string())?;
        count += 1;
    }

    zw.finish().map_err(|e| format!("完成压缩失败：{e}"))?;
    Ok(count)
}

fn collect_ext_files(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|x| x.ok()) {
        let p = e.path();
        let fname = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if fname.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            collect_ext_files(base, &p, out);
        } else if p.strip_prefix(base).map(|rel| is_allowed_ext_rel(rel)).unwrap_or(false) {
            out.push(p);
        }
    }
}

pub struct ImportOutcome {
    pub backup_dir: PathBuf,
    pub file_count: usize,
}

pub(crate) fn apply_backup_zip<R: Read + Seek>(reader: R, cfg_dir: &Path) -> Result<ImportOutcome, String> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| format!("无效的 zip 文件：{e}"))?;
    if zip.len() == 0 || zip.len() > MAX_ENTRIES {
        return Err(format!("压缩包文件数异常（{} 个）", zip.len()));
    }

    let mut entries: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| format!("读取条目失败：{e}"))?;
        if entry.unix_mode().map(|m| (m & 0o170000) == 0o120000).unwrap_or(false) {
            return Err("压缩包含符号链接，已拒绝".into());
        }
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().to_string();
        let Some(rel) = safe_entry_path(&raw_name)? else {
            return Err(format!("压缩包含非配置/扩展白名单文件：{raw_name}"));
        };
        // 防二次检查：绝不触碰 local/secrets.json
        if rel.components().count() >= 2 {
            let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
            if first != "extensions" {
                return Err(format!("非法目录：{raw_name}"));
            }
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(format!("单个文件超过 16MB：{raw_name}"));
        }
        let mut buf = Vec::with_capacity((entry.size().min(MAX_FILE_BYTES)) as usize);
        entry
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("解压失败：{e}"))?;
        if (buf.len() as u64) > MAX_FILE_BYTES {
            return Err(format!("单个文件实际解压超过 16MB：{raw_name}"));
        }
        total = total.saturating_add(buf.len() as u64);
        if total > MAX_TOTAL_BYTES {
            return Err("解压总大小超过 64MB 上限".into());
        }
        entries.push((rel, buf));
    }

    // 先完整校验 config.json 合法性，通过后再动磁盘
    let cfg_bytes = entries
        .iter()
        .find(|(p, _)| p.as_os_str() == "config.json")
        .map(|(_, b)| b.clone())
        .ok_or("压缩包里缺少 config.json，不是有效的 ClipLens 配置包")?;
    let imported_cfg: Config = serde_json::from_slice(&cfg_bytes)
        .map_err(|e| format!("config.json 格式不兼容：{e}"))?;

    // 1. 导入前完整备份本机配置与扩展目录
    let backup_dir = cfg_dir.join("backups").join(format!("pre-import-{}", timestamp_compact()));
    std::fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
    for f in ["config.json", "extension-state.json"] {
        let src = cfg_dir.join(f);
        if src.is_file() {
            std::fs::copy(&src, backup_dir.join(f)).map_err(|e| format!("备份 {f} 失败：{e}"))?;
        }
    }
    copy_dir_recursive(&cfg_dir.join("extensions"), &backup_dir.join("extensions"))?;

    // 2. 保留本机已填写的 API Key / 密钥（包内对应字段为空时，兼容本机 DPAPI 密文）
    let mut imported_cfg = imported_cfg;
    crate::config::decrypt_config(&mut imported_cfg);
    let local_cfg = std::fs::read_to_string(cfg_dir.join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Config>(&s).ok())
        .map(|mut c| {
            crate::config::decrypt_config(&mut c);
            c
        });
    if let Some(local) = local_cfg.as_ref() {
        preserve_local_secrets(&mut imported_cfg, local);
    }

    // 3. 原子写入配置与扩展源码（不删除本机额外已有的扩展）
    let mut count = 0usize;
    for (rel, data) in &entries {
        if rel.as_os_str() == MANIFEST_NAME {
            continue;
        }
        let out_path = if rel.as_os_str() == "config.json" {
            let disk_cfg = crate::config::encrypt_config_for_disk(&imported_cfg);
            let serialized = serde_json::to_vec_pretty(&disk_cfg).map_err(|e| e.to_string())?;
            atomic_write(&cfg_dir.join("config.json"), &serialized)?;
            count += 1;
            continue;
        } else {
            cfg_dir.join(rel)
        };
        atomic_write(&out_path, data)?;
        count += 1;
    }

    Ok(ImportOutcome { backup_dir, file_count: count })
}

/* ==================== Win32 原生保存 / 打开对话框 ==================== */

#[cfg(windows)]
fn timestamp_compact() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

#[cfg(not(windows))]
fn timestamp_compact() -> String { "backup".into() }

#[cfg(windows)]
fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn pick_file(save: bool, title: &str, default_name: &str) -> Result<Option<String>, String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    unsafe {
        let mut file_buf = vec![0u16; 2048];
        if !save {
            // 打开时初始缓冲区为空
        } else {
            let init = wide_z(default_name);
            let n = init.len().min(file_buf.len() - 1);
            file_buf[..n].copy_from_slice(&init[..n]);
        }
        // 过滤串要求双 \0 结尾
        let filter_raw = "ClipLens 配置包 (*.zip)\0*.zip\0所有文件 (*.*)\0*.*\0\0";
        let filter_u16: Vec<u16> = filter_raw.encode_utf16().collect();
        let title_w = wide_z(title);
        let def_ext = wide_z("zip");

        let owner = app_owner_hwnd();

        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter_u16.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title_w.as_ptr();
        ofn.lpstrDefExt = if save { def_ext.as_ptr() } else { std::ptr::null() };
        ofn.Flags = OFN_EXPLORER | OFN_HIDEREADONLY | OFN_NOCHANGEDIR
            | if save { OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST } else { OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST };

        let ok = if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            let err = CommDlgExtendedError();
            if err != 0 {
                return Err(format!("文件对话框打开失败（错误码 {err}）"));
            }
            return Ok(None);
        }
        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let path = String::from_utf16_lossy(&file_buf[..end]);
        if path.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(path))
    }
}

#[cfg(windows)]
fn app_owner_hwnd() -> windows_sys::Win32::Foundation::HWND {
    if let Some(w) = state::app().get_webview_window("settings") {
        if let Ok(h) = w.hwnd() {
            return h.0 as _;
        }
    }
    std::ptr::null_mut()
}

/* ==================== Tauri 命令 ==================== */

#[tauri::command]
pub async fn export_config_zip() -> Result<Option<String>, String> {
    let default_name = format!("ClipLens-backup-{}.zip", timestamp_compact());
    let Some(path) = pick_file(true, "导出 ClipLens 配置包", &default_name)? else {
        return Ok(None);
    };
    let p = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut path = p;
        if !path.to_lowercase().ends_with(".zip") {
            path.push_str(".zip");
        }
        let file = std::fs::File::create(&path).map_err(|e| format!("无法创建导出文件：{e}"))?;
        let cfg_dir = state::state().config_path.parent().ok_or("无法定位配置目录")?;
        let n = build_backup_zip(file, cfg_dir)?;
        crate::diag::log(format!("export_config_zip ok: {path} ({n} files, keys stripped)"));
        Ok(Some(path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn import_config_zip() -> Result<Option<serde_json::Value>, String> {
    let Some(path) = pick_file(false, "导入 ClipLens 配置包（自动备份当前配置）", "")? else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let file = std::fs::File::open(&path).map_err(|e| format!("无法打开所选文件：{e}"))?;
        let cfg_dir = state::state().config_path.parent().ok_or("无法定位配置目录")?;
        let outcome = apply_backup_zip(file, cfg_dir)?;

        // 同步刷新内存配置与扩展状态（含 extension-state.json）并通知前端
        let cfg_path = state::state().config_path.clone();
        let new_cfg = crate::config::load_or_create(&cfg_path);
        *state::state().config.lock().unwrap() = new_cfg;
        let _ = state::app().emit("config-updated", serde_json::json!({}));
        crate::ext::reload_all_from_disk();

        crate::diag::log(format!(
            "import_config_zip ok: {} files restored, backup at {}",
            outcome.file_count,
            outcome.backup_dir.display()
        ));
        Ok(Some(serde_json::json!({
            "file": path,
            "backupDir": outcome.backup_dir.to_string_lossy(),
            "fileCount": outcome.file_count,
        })))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn restart_cliplens(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        crate::release_single_instance_lock();
        app.restart();
    });
}

/* ==================== 单元测试 ==================== */

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("cliplens-bk-{}-{}-{}", tag, std::process::id(), nanos));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn export_strips_secrets_and_import_restores_safely() {
        let src = make_temp_dir("src");
        let dst = make_temp_dir("dst");
        std::fs::create_dir_all(src.join("extensions/memos-clip")).unwrap();
        std::fs::create_dir_all(src.join("local")).unwrap();
        std::fs::create_dir_all(dst.join("extensions")).unwrap();

        let mut cfg = crate::config::default_config();
        cfg.providers[0].api_key = "sk-LIVE-SECRET-ABC123".into();
        cfg.settings.baidu_secret = "BAIDU-SECRET-XYZ789".into();
        cfg.settings.baidu_app_id = "20260001".into();
        std::fs::write(src.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

        std::fs::write(
            src.join("extension-state.json"),
            r#"{"enabled":{"memos-clip":true},"values":{"memos-clip":{"url":"https://memos.example.com"}}}"#,
        ).unwrap();
        std::fs::write(src.join("local/secrets.json"), r#"{"memos-clip":{"token":"dpapi:DEADBEEF"}}"#).unwrap();
        std::fs::write(src.join("extensions/memos-clip/manifest.json"), r#"{"id":"memos-clip","name":"Memos"}"#).unwrap();
        std::fs::write(src.join("extensions/memos-clip/main.js"), "function saveMemo(){}").unwrap();
        std::fs::write(src.join("extensions/memos-clip/data.json"), r#"{"cached_token":"script-stored-secret"}"#).unwrap();

        // 导出到内存 zip
        let mut cursor = Cursor::new(Vec::new());
        build_backup_zip(&mut cursor, &src).unwrap();
        let zip_bytes = cursor.into_inner();

        // 逐个解压条目检查：任何字节里都不允许出现真实密钥
        let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes.clone())).unwrap();
        let mut names = Vec::new();
        for i in 0..archive.len() {
            let mut e = archive.by_index(i).unwrap();
            names.push(e.name().to_string());
            let mut s = String::new();
            e.read_to_string(&mut s).unwrap();
            assert!(!s.contains("sk-LIVE-SECRET-ABC123"), "apiKey leaked in {}", e.name());
            assert!(!s.contains("BAIDU-SECRET-XYZ789"), "baiduSecret leaked in {}", e.name());
            assert!(!s.contains("script-stored-secret"), "data.json leaked");
            assert!(!s.contains("DEADBEEF"), "dpapi secret leaked");
        }
        assert!(names.contains(&"extensions/memos-clip/main.js".to_string()));
        assert!(names.contains(&"extensions/memos-clip/manifest.json".to_string()));
        assert!(!names.iter().any(|n| n.contains("data.json")));
        assert!(!names.iter().any(|n| n.contains("secrets.json")));

        // 目标机已有自己的 API Key：导入后不应被包内空值抹掉
        let mut local_cfg = crate::config::default_config();
        local_cfg.providers[0].api_key = "sk-LOCAL-KEEP-ME".into();
        std::fs::write(dst.join("config.json"), serde_json::to_string_pretty(&local_cfg).unwrap()).unwrap();

        let res = apply_backup_zip(Cursor::new(zip_bytes), &dst).unwrap();
        assert!(res.backup_dir.exists(), "pre-import backup dir must exist");
        assert!(dst.join("extensions/memos-clip/main.js").exists());
        assert!(!dst.join("local/secrets.json").exists());

        let after_raw: Config = serde_json::from_str(&std::fs::read_to_string(dst.join("config.json")).unwrap()).unwrap();
        // 磁盘上应为 DPAPI 密文，而非明文
        assert!(after_raw.providers[0].api_key.starts_with("dpapi:"));
        let mut after = after_raw;
        crate::config::decrypt_config(&mut after);
        assert_eq!(after.providers[0].api_key, "sk-LOCAL-KEEP-ME");
        assert_eq!(after.settings.baidu_app_id, "20260001");
        // 百度 secret 本机原本没有，导入后仍为空，但不会被写入包外内容
        assert!(after.settings.baidu_secret.is_empty());

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn traversal_and_unexpected_files_rejected() {
        assert!(safe_entry_path("../evil.json").is_err());
        assert!(safe_entry_path("/abs/config.json").is_err());
        assert!(safe_entry_path("C:/evil.json").is_err());
        assert!(safe_entry_path("extensions\\evil.json").is_err());
        assert!(safe_entry_path("local/secrets.json").unwrap().is_none());
        assert!(safe_entry_path("extensions/.hidden/x.json").unwrap().is_none());
        assert!(safe_entry_path("extensions/memos-clip/data.json").unwrap().is_none());
        assert!(safe_entry_path("extensions/memos-clip/main.js").unwrap().is_some());
        assert!(safe_entry_path("config.json").unwrap().is_some());
    }
}
