//! QuickJS execution sandbox for ClipLens extensions.
//!
//! - A fresh Runtime + Context is created per execution on a blocking worker thread
//!   and dropped when it finishes. Idle resident cost of the engine is ~0 MB.
//! - Single native bridge (`__cliplens_host(cmd, jsonPayload) -> jsonEnvelope`).
//! - Host calls run synchronously on the script's own worker thread (network via
//!   reqwest blocking client). Scripts use plain synchronous functions.
//! - Hard limits: QuickJS memory limit, interrupt deadline + cancel flag, capped HTTP
//!   body reads, capped per-extension storage size, explicit capability permissions.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{Context, Ctx, Function, Runtime};
use serde_json::{json, Value};
use windows_sys::Win32::UI::Shell::ShellExecuteW;

use crate::ext::Permissions;
use crate::state::state;

const MAX_HTTP_BODY: usize = 16 * 1024 * 1024;
const MAX_ACCUM_TEXT: usize = 4 * 1024 * 1024;
const MAX_STORAGE_BYTES: usize = 256 * 1024;

struct StreamState {
    resp: reqwest::blocking::Response,
    pending: Vec<u8>,
}

thread_local! {
    static STREAMS: RefCell<HashMap<u32, StreamState>> = RefCell::new(HashMap::new());
}

static STREAM_IDS: AtomicU32 = AtomicU32::new(1);
static STORAGE_LOCK: Mutex<()> = Mutex::new(());

pub struct ScriptEnv {
    pub ext_id: String,
    pub ext_dir: PathBuf,
    pub input: Value,
    pub options: Value,
    pub permissions: Permissions,
    pub cancel: Arc<AtomicBool>,
    pub deadline: Instant,
}

pub struct ExecOutput {
    pub value: Value,
    pub logs: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug)]
pub struct ExecError {
    pub message: String,
    pub logs: Vec<String>,
    pub elapsed_ms: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn execute(
    env: Arc<ScriptEnv>,
    script_body: Option<&str>,
    main_code: Option<&str>,
    entry: &str,
    timeout_ms: u64,
    memory_mb: u32,
) -> Result<Value, String> {
    execute_with_logs(env, script_body, main_code, entry, timeout_ms, memory_mb)
        .map(|o| o.value)
        .map_err(|e| e.message)
}

#[allow(clippy::too_many_arguments)]
pub fn execute_with_logs(
    env: Arc<ScriptEnv>,
    script_body: Option<&str>,
    main_code: Option<&str>,
    entry: &str,
    timeout_ms: u64,
    memory_mb: u32,
) -> Result<ExecOutput, ExecError> {
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel::<Result<ExecOutput, ExecError>>();
    let timeout_ms = timeout_ms.clamp(1000, 120_000);
    let script_body = script_body.map(|s| s.to_string());
    let main_code = main_code.map(|s| s.to_string());
    let entry = entry.to_string();

    let worker_env = Arc::clone(&env);
    std::thread::Builder::new()
        .name(format!("extjs-{}", env.ext_id))
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_inner(&worker_env, script_body.as_deref(), main_code.as_deref(), &entry, timeout_ms, memory_mb)
            }))
            .unwrap_or_else(|_| Err(ExecError {
                message: "扩展脚本内部异常退出".to_string(),
                logs: Vec::new(),
                elapsed_ms: 0,
            }));
            let _ = tx.send(res);
        })
        .map_err(|e| ExecError {
            message: format!("无法启动扩展执行线程: {e}"),
            logs: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })?;

    let rx_deadline = Duration::from_millis(timeout_ms + 3000);
    match rx.recv_timeout(rx_deadline) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            env.cancel.store(true, Ordering::Relaxed);
            Err(ExecError {
                message: format!("扩展执行超时（超过 {} 秒），已强制中断", timeout_ms / 1000),
                logs: Vec::new(),
                elapsed_ms: started.elapsed().as_millis() as u64,
            })
        }
        Err(_) => Err(ExecError {
            message: "扩展执行线程意外断开".into(),
            logs: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        }),
    }
}

fn run_inner(
    env: &Arc<ScriptEnv>,
    script_body: Option<&str>,
    main_code: Option<&str>,
    entry: &str,
    timeout_ms: u64,
    memory_mb: u32,
) -> Result<ExecOutput, ExecError> {
    let started = Instant::now();
    let mk_err = |message: String, logs: Vec<String>| ExecError {
        message,
        logs,
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    let rt = Runtime::new().map_err(|e| mk_err(format!("QuickJS 初始化失败: {e}"), Vec::new()))?;
    rt.set_memory_limit((memory_mb.clamp(8, 128) as usize) * 1024 * 1024);
    rt.set_max_stack_size(512 * 1024);

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let cancel = env.cancel.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        cancel.load(Ordering::Relaxed) || Instant::now() >= deadline
    })));

    let ctx = Context::full(&rt).map_err(|e| mk_err(format!("QuickJS 上下文创建失败: {e}"), Vec::new()))?;
    let env2 = env.clone();
    let res = ctx.with(|ctx| -> Result<String, rquickjs::Error> {
        let bridge = Function::new(ctx.clone(), move |cmd: String, payload: String| -> String {
            host_call_safe(&env2, &cmd, &payload)
        })?;
        ctx.globals().set("__cliplens_host", bridge)?;
        let js = build_wrapper(script_body, main_code, entry, env);
        ctx.eval::<String, _>(js)
    });

    match res {
        Ok(s) => {
            let v: Value = serde_json::from_str(&s)
                .map_err(|e| mk_err(format!("扩展返回值解析失败: {e}"), Vec::new()))?;
            let logs: Vec<String> = v
                .get("logs")
                .and_then(|x| x.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if v.get("ok").and_then(|x| x.as_bool()).unwrap_or(false) {
                Ok(ExecOutput {
                    value: v.get("value").cloned().unwrap_or(Value::Null),
                    logs,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                })
            } else {
                Err(mk_err(
                    v.get("error").and_then(|x| x.as_str()).unwrap_or("未知脚本错误").to_string(),
                    logs,
                ))
            }
        }
        Err(e) => {
            if env.cancel.load(Ordering::Relaxed) {
                Err(mk_err("扩展已取消".into(), Vec::new()))
            } else if Instant::now() >= deadline {
                Err(mk_err(
                    format!("扩展执行超时（超过 {} 秒），已中断死循环或阻塞脚本", timeout_ms / 1000),
                    Vec::new(),
                ))
            } else {
                let detail = extract_exception(&ctx);
                Err(mk_err(format!("脚本执行异常: {detail} ({e})"), Vec::new()))
            }
        }
    }
}

fn extract_exception(ctx: &Context) -> String {
    ctx.with(|c: Ctx| {
        let caught = c.catch();
        if let Some(obj) = caught.as_object() {
            let msg: String = obj.get::<_, String>("message").unwrap_or_default();
            let st: String = obj.get::<_, String>("stack").unwrap_or_default();
            if !msg.is_empty() {
                return if !st.is_empty() && !st.contains(&msg) { format!("{msg}\n{st}") } else { msg };
            }
            if !st.is_empty() {
                return st;
            }
        }
        "引擎执行被中断".to_string()
    })
}

fn build_wrapper(script_body: Option<&str>, main_code: Option<&str>, entry: &str, env: &ScriptEnv) -> String {
    let body = script_body.unwrap_or("");
    let has_body = !body.trim().is_empty();
    let body_lit = serde_json::to_string(body).unwrap_or_else(|_| "\"\"".into());
    let main_lit = serde_json::to_string(main_code.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let entry_lit = serde_json::to_string(entry).unwrap_or_else(|_| "\"run\"".into());
    let input_lit = serde_json::to_string(&env.input).unwrap_or_else(|_| "{}".into());
    let options_lit = serde_json::to_string(&env.options).unwrap_or_else(|_| "{}".into());
    let perm_lit = serde_json::to_string(&env.permissions).unwrap_or_else(|_| "{}".into());
    let ext_dir_lit = serde_json::to_string(&env.ext_dir.to_string_lossy().to_string()).unwrap_or_else(|_| "\"\"".into());
    let ext_id_lit = serde_json::to_string(&env.ext_id).unwrap_or_else(|_| "\"\"".into());

    WRAPPER_TEMPLATE
        .replace("__INPUT_LIT__", &input_lit)
        .replace("__OPTIONS_LIT__", &options_lit)
        .replace("__PERM_LIT__", &perm_lit)
        .replace("__EXT_DIR_LIT__", &ext_dir_lit)
        .replace("__EXT_ID_LIT__", &ext_id_lit)
        .replace("__MAX_ACCUM__", &MAX_ACCUM_TEXT.to_string())
        .replace("__MAIN_LIT__", &main_lit)
        .replace("__BODY_LIT__", &body_lit)
        .replace("__HAS_BODY__", if has_body { "true" } else { "false" })
        .replace("__ENTRY_LIT__", &entry_lit)
}

const WRAPPER_TEMPLATE: &str = r#"(function() {
  "use strict";
  try {
    if (typeof globalThis.TextEncoder === 'undefined') {
      globalThis.TextEncoder = function() {};
      globalThis.TextEncoder.prototype.encode = function(str) {
        str = String(str);
        var out = [];
        for (var i = 0; i < str.length; i++) {
          var c = str.charCodeAt(i);
          if (c >= 0xD800 && c <= 0xDBFF && i + 1 < str.length) {
            var c2 = str.charCodeAt(i + 1);
            if (c2 >= 0xDC00 && c2 <= 0xDFFF) { c = 0x10000 + ((c - 0xD800) << 10) + (c2 - 0xDC00); i++; }
          }
          if (c < 0x80) out.push(c);
          else if (c < 0x800) out.push(0xC0 | (c >> 6), 0x80 | (c & 0x3F));
          else if (c < 0x10000) out.push(0xE0 | (c >> 12), 0x80 | ((c >> 6) & 0x3F), 0x80 | (c & 0x3F));
          else out.push(0xF0 | (c >> 18), 0x80 | ((c >> 12) & 0x3F), 0x80 | ((c >> 6) & 0x3F), 0x80 | (c & 0x3F));
        }
        return new Uint8Array(out);
      };
    }
    if (typeof globalThis.TextDecoder === 'undefined') {
      globalThis.TextDecoder = function() {};
      globalThis.TextDecoder.prototype.decode = function(buf) {
        var b = (buf instanceof Uint8Array) ? buf : new Uint8Array(buf || []);
        var s = '', i = 0;
        while (i < b.length) {
          var c = b[i++];
          if (c < 0x80) { s += String.fromCharCode(c); continue; }
          var n = (c < 0xE0) ? 1 : (c < 0xF0) ? 2 : 3;
          var cp = c & ((1 << (6 - n)) - 1);
          for (var k = 0; k < n && i < b.length; k++) cp = (cp << 6) | (b[i++] & 0x3F);
          if (cp > 0xFFFF) { cp -= 0x10000; s += String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF)); }
          else s += String.fromCharCode(cp);
        }
        return s;
      };
    }
    var __b64abc = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    if (typeof globalThis.btoa === 'undefined') {
      globalThis.btoa = function(bin) {
        bin = String(bin); var out = '';
        for (var i = 0; i < bin.length; i += 3) {
          var a = bin.charCodeAt(i) & 0xFF, b = i + 1 < bin.length ? bin.charCodeAt(i + 1) & 0xFF : null, c = i + 2 < bin.length ? bin.charCodeAt(i + 2) & 0xFF : null;
          out += __b64abc[a >> 2] + __b64abc[((a & 3) << 4) | (b === null ? 0 : b >> 4)] + (b === null ? '=' : __b64abc[((b & 15) << 2) | (c === null ? 0 : c >> 6)]) + (c === null ? '=' : __b64abc[c & 63]);
        }
        return out;
      };
    }
    if (typeof globalThis.atob === 'undefined') {
      globalThis.atob = function(b64) {
        b64 = String(b64).replace(/[\s=]/g, ''); var out = '', buf = 0, bits = 0;
        for (var i = 0; i < b64.length; i++) { var v = __b64abc.indexOf(b64[i]); if (v < 0) continue; buf = (buf << 6) | v; bits += 6; if (bits >= 8) { bits -= 8; out += String.fromCharCode((buf >> bits) & 0xFF); } }
        return out;
      };
    }
    var __failed = null;
    var __logs = [];
    var __logBytes = 0;
    function __pushLog(level, args) {
      if (__logs.length >= 100 || __logBytes >= 16384) return;
      var parts = [];
      for (var i = 0; i < args.length; i++) {
        var a = args[i];
        if (typeof a === 'string') parts.push(a);
        else { try { parts.push(JSON.stringify(a)); } catch (_) { parts.push(String(a)); } }
      }
      var line = '[' + level + '] ' + parts.join(' ');
      if (line.length > 1000) line = line.slice(0, 1000) + '…';
      __logs.push(line);
      __logBytes += line.length;
    }
    globalThis.console = {
      log: function() { __pushLog('LOG', arguments); },
      info: function() { __pushLog('INFO', arguments); },
      warn: function() { __pushLog('WARN', arguments); },
      error: function() { __pushLog('ERROR', arguments); },
      debug: function() { __pushLog('DEBUG', arguments); }
    };
    function __host(cmd, payload) {
      var raw = __cliplens_host(cmd, JSON.stringify(payload || {}));
      var env = JSON.parse(raw);
      if (!env || !env.ok) throw new Error((env && env.error) || ("宿主调用失败: " + cmd));
      return env.data;
    }
    var input = __INPUT_LIT__;
    var options = __OPTIONS_LIT__;
    var permissions = __PERM_LIT__;
    var __handlers = {};
    function register(name, fn) {
      if (typeof name === 'string' && typeof fn === 'function') __handlers[name] = fn;
      else if (name && typeof name === 'object') { for (var k in name) if (typeof name[k] === 'function') __handlers[k] = name[k]; }
      return name;
    }
    function __wrapResp(status, headers, body) {
      return {
        ok: status >= 200 && status < 300,
        status: status,
        headers: headers || {},
        text: function() { return body; },
        json: function() { return JSON.parse(body); }
      };
    }
    var cliplens = {
      input: input,
      options: options,
      context: {
        appName: input.app || '',
        process: input.app || '',
        extensionDir: __EXT_DIR_LIT__,
        extId: __EXT_ID_LIT__,
        permissions: permissions
      },
      copy: function(t) { __host('clipboard.set', { text: String(t) }); return true; },
      copyText: function(t) { __host('clipboard.set', { text: String(t) }); return true; },
      readClipboard: function() { return __host('clipboard.get', {}).text; },
      paste: function(t) { __host('clipboard.paste', { text: String(t === undefined ? input.text : t) }); return true; },
      pasteText: function(t) { __host('clipboard.paste', { text: String(t) }); return true; },
      openUrl: function(u) { __host('open.url', { url: String(u) }); return true; },
      openPath: function(p) { __host('open.path', { path: String(p) }); return true; },
      toast: function(t) { __host('ui.toast', { text: String(t) }); return true; },
      showSuccess: function(t) { __host('ui.toast', { text: t ? String(t) : '已完成 ✓' }); return true; },
      showFailure: function(msg) { __failed = String(msg || '操作失败'); return undefined; },
      showText: function(t, opts) {
        var title = '';
        if (opts && typeof opts === 'object' && opts.title) title = String(opts.title);
        __host('ui.bubble', { title: title, text: String(t) }); return true;
      },
      bubble: function(title, text) {
        if (text === undefined) { text = title; title = ''; }
        __host('ui.bubble', { title: String(title || ''), text: String(text) }); return true;
      },
      sleep: function(ms) { __host('sleep', { ms: Number(ms) || 0 }); return true; },
      fetch: function(url, opts) {
        opts = opts || {};
        var headers = {};
        for (var k in (opts.headers || {})) headers[k] = String(opts.headers[k]);
        var body = opts.body !== undefined && opts.body !== null ? String(opts.body) : null;
        if (opts.json !== undefined) {
          body = JSON.stringify(opts.json);
          headers['Content-Type'] = headers['Content-Type'] || 'application/json';
        }
        var timeoutMs = Math.min(120000, Math.max(1000, Number(opts.timeout || opts.timeoutMs || 15000)));
        var p = {
          method: String(opts.method || (body !== null ? 'POST' : 'GET')).toUpperCase(),
          url: String(url),
          headers: headers,
          body: body,
          timeoutMs: timeoutMs
        };
        if (typeof opts.onChunk === 'function') {
          var st = __host('http.start', p);
          var acc = '';
          try {
            while (true) {
              var r = __host('http.read', { handle: st.handle });
              if (r.done) break;
              var ch = String(r.chunk || '');
              if (!ch) continue;
              if (acc.length < __MAX_ACCUM__) acc += ch.slice(0, __MAX_ACCUM__ - acc.length);
              opts.onChunk(ch);
            }
          } finally {
            __host('http.close', { handle: st.handle });
          }
          return __wrapResp(st.status, st.headers, acc);
        }
        var full = __host('http.fetch', p);
        return __wrapResp(full.status, full.headers, full.body);
      },
      ai: {
        chat: function(o) {
          o = o || {};
          var r = __host('ai.chat', {
            prompt: String(o.prompt || ''),
            system: String(o.system || ''),
            text: o.text !== undefined ? String(o.text) : input.text,
            model: String(o.model || ''),
            provider: String(o.provider || ''),
            timeoutMs: Number(o.timeoutMs || 60000)
          });
          return r.text;
        },
        open: function(o) {
          o = o || {};
          __host('ai.open', {
            prompt: String(o.prompt || ''),
            title: String(o.title || o.name || 'AI 助手'),
            text: o.text !== undefined ? String(o.text) : input.text,
            model: String(o.model || ''),
            provider: String(o.provider || '')
          });
          return true;
        }
      },
      storage: {
        get: function(key) { return __host('storage.get', { key: String(key) }).value; },
        set: function(key, val) { __host('storage.set', { key: String(key), value: val === undefined ? null : val }); return true; }
      },
      run: function(cmd, args, opts) {
        opts = opts || {};
        return __host('proc.run', { cmd: String(cmd), args: args || [], timeoutMs: Number(opts.timeoutMs || 10000) });
      },
      spawn: function(cmd, args) {
        return __host('proc.spawn', { cmd: String(cmd), args: args || [] });
      },
      register: register
    };
    globalThis.cliplens = cliplens;

    var mainSrc = __MAIN_LIT__;
    if (mainSrc.trim()) {
      var mainFn = new Function('register', 'cliplens', 'cliplensApi', 'options', '"use strict";\n' + mainSrc);
      mainFn(register, cliplens, cliplens, options);
    }
    var fn;
    if (__HAS_BODY__) {
      fn = new Function('input', 'options', 'cliplens', 'cliplensApi', '"use strict";\n' + __BODY_LIT__);
    } else {
      var entry = __ENTRY_LIT__ || 'run';
      fn = __handlers[entry] || (typeof globalThis[entry] === 'function' ? globalThis[entry] : null);
      if (!fn && entry === 'run') fn = __handlers['main'] || null;
      if (!fn) { var keys = Object.keys(__handlers); if (keys.length === 1) fn = __handlers[keys[0]]; }
      if (!fn) throw new Error('在 main.js 中找不到入口函数：' + entry + '（可用 register("' + entry + '", function(input, options, cliplens) { ... }) 注册）');
    }
    var result = fn(input, options, cliplens, cliplens);
    if (__failed !== null) return JSON.stringify({ ok: false, error: __failed, logs: __logs });
    if (result && typeof result.then === 'function') {
      throw new Error('扩展脚本请使用同步写法（cliplens.fetch / cliplens.ai.chat 直接同步返回结果，无需 async/await）');
    }
    var norm = (result === undefined || result === null) ? null : result;
    return JSON.stringify({ ok: true, value: norm, logs: __logs });
  } catch (e) {
    var msg = (e && e.message) ? String(e.message) : String(e);
    var st = (e && e.stack) ? String(e.stack) : '';
    var detail = msg + ((st && st.indexOf(msg) < 0) ? ('\n' + st) : '');
    return JSON.stringify({ ok: false, error: detail, logs: __logs });
  }
})()"#;

fn host_call_safe(env: &ScriptEnv, cmd: &str, payload: &str) -> String {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host_call(env, cmd, payload)));
    match r {
        Ok(Ok(data)) => json!({ "ok": true, "data": data }).to_string(),
        Ok(Err(msg)) => json!({ "ok": false, "error": msg }).to_string(),
        Err(_) => json!({ "ok": false, "error": "宿主接口内部异常" }).to_string(),
    }
}

fn parse_payload(payload: &str) -> Value {
    serde_json::from_str(payload).unwrap_or_else(|_| json!({}))
}

fn check_deadline(env: &ScriptEnv) -> Result<(), String> {
    if env.cancel.load(Ordering::Relaxed) || Instant::now() > env.deadline {
        Err("扩展执行已超时或取消".into())
    } else {
        Ok(())
    }
}

fn host_call(env: &ScriptEnv, cmd: &str, payload: &str) -> Result<Value, String> {
    let p = parse_payload(payload);
    match cmd {
        "clipboard.set" => {
            require_perm(env.permissions.clipboard, "clipboard")?;
            let t = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            if crate::clipboard::set_text(t) {
                Ok(json!(true))
            } else {
                Err("写入剪贴板失败（可能被其它程序占用）".into())
            }
        }
        "clipboard.get" => {
            require_perm(env.permissions.clipboard, "clipboard")?;
            Ok(json!({ "text": crate::clipboard::read_text().unwrap_or_default() }))
        }
        "clipboard.paste" => {
            require_perm(env.permissions.clipboard, "clipboard")?;
            let t = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            crate::clipboard::paste_text(t)?;
            Ok(json!(true))
        }
        "ui.toast" => {
            let t = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            crate::win::push_bubble(json!({ "title": "", "text": t, "pinnable": false, "toast": true }));
            Ok(json!(true))
        }
        "ui.bubble" => {
            let title = p.get("title").and_then(|x| x.as_str()).unwrap_or("");
            let text = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            crate::win::push_bubble(json!({ "title": title, "text": text, "pinnable": true, "toast": false }));
            Ok(json!(true))
        }
        "open.url" => {
            require_perm(env.permissions.open_url, "openUrl")?;
            let u = p.get("url").and_then(|x| x.as_str()).unwrap_or("");
            crate::actions::open_external_url(u)?;
            Ok(json!(true))
        }
        "open.path" => {
            require_perm(env.permissions.open_url, "openPath")?;
            let path = p.get("path").and_then(|x| x.as_str()).unwrap_or("").trim();
            if path.is_empty() {
                return Err("路径为空".into());
            }
            open_local_path(path)?;
            Ok(json!(true))
        }
        "http.fetch" => {
            require_perm(env.permissions.network, "network")?;
            check_deadline(env)?;
            let (method, url, headers, body, timeout_ms) = parse_http_req(&p)?;
            let client = blocking_client(timeout_ms)?;
            let mut req = client.request(method, &url).headers(headers);
            if let Some(b) = body {
                req = req.body(b);
            }
            let resp = req.send().map_err(|e| format!("网络请求失败: {e}"))?;
            let status = resp.status().as_u16();
            let hmap = headers_to_json(resp.headers());
            let mut bytes = Vec::new();
            resp.take((MAX_HTTP_BODY + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("读取响应失败: {e}"))?;
            if bytes.len() > MAX_HTTP_BODY {
                return Err("响应正文超过 16MB 上限".into());
            }
            Ok(json!({ "status": status, "headers": hmap, "body": String::from_utf8_lossy(&bytes).to_string() }))
        }
        "http.start" => {
            require_perm(env.permissions.network, "network")?;
            check_deadline(env)?;
            let (method, url, headers, body, timeout_ms) = parse_http_req(&p)?;
            let client = blocking_client(timeout_ms)?;
            let mut req = client.request(method, &url).headers(headers);
            if let Some(b) = body {
                req = req.body(b);
            }
            let resp = req.send().map_err(|e| format!("流式请求失败: {e}"))?;
            let status = resp.status().as_u16();
            let hmap = headers_to_json(resp.headers());
            let handle = STREAM_IDS.fetch_add(1, Ordering::Relaxed);
            STREAMS.with(|s| s.borrow_mut().insert(handle, StreamState { resp, pending: Vec::new() }));
            Ok(json!({ "handle": handle, "status": status, "headers": hmap }))
        }
        "http.read" => {
            check_deadline(env)?;
            let handle = p.get("handle").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            STREAMS.with(|s| {
                let mut map = s.borrow_mut();
                let Some(st) = map.get_mut(&handle) else { return Err("流句柄不存在或已关闭".into()) };
                let mut tmp = [0u8; 8192];
                let n = st.resp.read(&mut tmp).map_err(|e| format!("流读取失败: {e}"))?;
                if n == 0 {
                    let tail = String::from_utf8_lossy(&st.pending).to_string();
                    st.pending.clear();
                    map.remove(&handle);
                    return Ok(json!({ "done": true, "chunk": tail }));
                }
                st.pending.extend_from_slice(&tmp[..n]);
                let mut emit_len = match std::str::from_utf8(&st.pending) {
                    Ok(_) => st.pending.len(),
                    Err(e) => e.valid_up_to(),
                };
                if emit_len > 65536 {
                    emit_len = 65536;
                }
                if emit_len == 0 {
                    if st.pending.len() >= 4 {
                        emit_len = st.pending.len().min(65536);
                    } else {
                        return Ok(json!({ "done": false, "chunk": "" }));
                    }
                }
                let chunk = String::from_utf8_lossy(&st.pending[..emit_len]).to_string();
                st.pending.drain(..emit_len);
                Ok(json!({ "done": false, "chunk": chunk }))
            })
        }
        "http.close" => {
            let handle = p.get("handle").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            STREAMS.with(|s| s.borrow_mut().remove(&handle));
            Ok(json!(true))
        }
        "ai.chat" => {
            require_perm(env.permissions.network, "network")?;
            check_deadline(env)?;
            let text = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            let prompt = p.get("prompt").and_then(|x| x.as_str()).unwrap_or("");
            let system = p.get("system").and_then(|x| x.as_str()).unwrap_or("");
            let model = p.get("model").and_then(|x| x.as_str()).unwrap_or("");
            let pid = p.get("provider").and_then(|x| x.as_str()).unwrap_or("");
            let timeout_ms = p.get("timeoutMs").and_then(|x| x.as_u64()).unwrap_or(60000);
            let out = ai_chat_once(text, prompt, system, model, pid, timeout_ms)?;
            Ok(json!({ "text": out }))
        }
        "ai.open" => {
            require_perm(env.permissions.network, "network")?;
            check_deadline(env)?;
            let prompt = p.get("prompt").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let text = p.get("text").and_then(|x| x.as_str()).unwrap_or("");
            let title = p.get("title").and_then(|x| x.as_str()).unwrap_or("AI 助手").to_string();
            let act = crate::config::Action {
                id: format!("ext-{}", env.ext_id),
                name: title,
                icon: String::new(),
                kind: "ai".into(),
                builtin: String::new(),
                command: String::new(),
                url: String::new(),
                args: Vec::new(),
                provider: p.get("provider").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                model: p.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                prompt,
                display: "window".into(),
                enabled: true,
            };
            crate::ai::open_action(&act, text)?;
            Ok(json!(true))
        }
        "sleep" => {
            let target = p.get("ms").and_then(|x| x.as_u64()).unwrap_or(0).min(10_000);
            let start = Instant::now();
            while start.elapsed().as_millis() < target as u128 {
                check_deadline(env)?;
                let remain = target as u128 - start.elapsed().as_millis();
                std::thread::sleep(Duration::from_millis(remain.min(50) as u64));
            }
            Ok(json!(true))
        }
        "storage.get" => {
            let key = p.get("key").and_then(|x| x.as_str()).unwrap_or("");
            if key.is_empty() || key.len() > 128 {
                return Err("storage 键名无效".into());
            }
            let _g = STORAGE_LOCK.lock().unwrap();
            let map = read_storage(&env.ext_dir);
            Ok(json!({ "value": map.get(key).cloned().unwrap_or(Value::Null) }))
        }
        "storage.set" => {
            let key = p.get("key").and_then(|x| x.as_str()).unwrap_or("");
            if key.is_empty() || key.len() > 128 {
                return Err("storage 键名无效".into());
            }
            let val = p.get("value").cloned().unwrap_or(Value::Null);
            let _g = STORAGE_LOCK.lock().unwrap();
            let mut map = read_storage(&env.ext_dir);
            if !map.contains_key(key) && map.len() >= 500 {
                return Err("storage 键数已达上限（500）".into());
            }
            if val.is_null() {
                map.remove(key);
            } else {
                map.insert(key.to_string(), val);
            }
            let path = env.ext_dir.join("data.json");
            let s = serde_json::to_string(&map).map_err(|e| e.to_string())?;
            if s.len() > MAX_STORAGE_BYTES {
                return Err("storage 数据超过 256KB 上限".into());
            }
            std::fs::write(path, s).map_err(|e| format!("写入 storage 失败: {e}"))?;
            Ok(json!(true))
        }
        "proc.run" => {
            require_perm(env.permissions.shell, "shell")?;
            check_deadline(env)?;
            let cmd_s = p.get("cmd").and_then(|x| x.as_str()).unwrap_or("").trim();
            if cmd_s.is_empty() {
                return Err("命令为空".into());
            }
            let args: Vec<String> = p.get("args").and_then(|x| x.as_array())
                .map(|a| a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
                .unwrap_or_default();
            let timeout_ms = p.get("timeoutMs").and_then(|x| x.as_u64()).unwrap_or(10000).clamp(500, 30_000);
            proc_run(cmd_s, &args, timeout_ms)
        }
        "proc.spawn" => {
            require_perm(env.permissions.shell, "shell")?;
            let cmd_s = p.get("cmd").and_then(|x| x.as_str()).unwrap_or("").trim();
            if cmd_s.is_empty() {
                return Err("程序路径为空".into());
            }
            let args: Vec<String> = p.get("args").and_then(|x| x.as_array())
                .map(|a| a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
                .unwrap_or_default();
            use std::os::windows::process::CommandExt;
            let child = std::process::Command::new(cmd_s)
                .args(&args)
                .creation_flags(0x08000000)
                .spawn()
                .map_err(|e| format!("启动程序失败: {e}"))?;
            Ok(json!({ "ok": true, "pid": child.id() }))
        }
        other => Err(format!("未知宿主接口: {other}")),
    }
}

/// One-shot non-streaming AI call using the global provider config. The API key
/// never leaves Rust. Shared by JS `cliplens.ai.chat` and native `display:"bubble"`.
pub(crate) fn ai_chat_once(
    text: &str,
    prompt: &str,
    system: &str,
    model: &str,
    provider_id: &str,
    timeout_ms: u64,
) -> Result<String, String> {
    let user_content = if prompt.trim().is_empty() {
        text.to_string()
    } else if prompt.contains("{{text}}") {
        prompt.replace("{{text}}", text)
    } else if text.is_empty() {
        prompt.to_string()
    } else {
        format!("{}\n\n{}", prompt.trim(), text)
    };
    if user_content.trim().is_empty() {
        return Err("AI 请求的文本为空".into());
    }
    let cfg = state().config.lock().unwrap().clone();
    let provider = crate::ai::resolve_provider(&cfg, provider_id)
        .ok_or("没有可用的 AI 服务商，请先在设置中配置并启用")?;
    let model = if model.trim().is_empty() {
        provider.models.first().cloned().unwrap_or_default()
    } else {
        model.trim().to_string()
    };
    if model.is_empty() {
        return Err("服务商未配置模型".into());
    }
    let timeout_ms = timeout_ms.clamp(5000, 120_000);
    let mut msgs = Vec::new();
    if !system.trim().is_empty() {
        msgs.push(json!({ "role": "system", "content": system }));
    }
    msgs.push(json!({ "role": "user", "content": user_content }));
    let client = blocking_client(timeout_ms)?;
    let mut req = client
        .post(format!("{}/chat/completions", provider.base_url.trim_end_matches('/')))
        .json(&json!({ "model": model, "messages": msgs, "stream": false }));
    if !provider.api_key.is_empty() {
        req = req.bearer_auth(&provider.api_key);
    }
    let resp = req.send().map_err(|e| format!("AI 请求失败: {e}"))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| format!("AI 响应读取失败: {e}"))?;
    if !status.is_success() {
        let short: String = body.chars().take(300).collect();
        return Err(format!("AI HTTP {}: {}", status.as_u16(), short));
    }
    let preview: String = body.chars().take(200).collect();
    let v: Value = serde_json::from_str(&body)
        .map_err(|_| format!("AI 响应不是有效 JSON: {preview}"))?;
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(format!("AI 接口错误: {err}"));
    }
    let content = extract_ai_text(&v["choices"][0]["message"]["content"]);
    if content.trim().is_empty() {
        return Err("AI 返回了空内容".into());
    }
    Ok(content)
}

const BLOCKED_OPEN_EXTS: &[&str] = &[
    "exe", "com", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe",
    "js", "jse", "wsf", "wsh", "hta", "msi", "msp", "mst", "msc",
    "scr", "pif", "lnk", "url", "reg", "cpl", "inf", "jar", "py", "pyw", "rb", "sh",
];

pub(crate) fn validate_local_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("路径为空".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("路径包含非法控制字符".into());
    }
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return Err("安全限制：禁止通过 openPath 打开 UNC 网络路径".into());
    }
    // Reject URI schemes (e.g. file:, ms-msdt:, powershell:); only allow drive prefix like C:\ or C:/
    if let Some(colon) = trimmed.find(':') {
        let is_drive = colon == 1
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && matches!(trimmed.as_bytes().get(2), Some(b'\\') | Some(b'/'));
        if !is_drive {
            return Err("安全限制：openPath 仅支持本地文件路径，不支持协议 URI".into());
        }
    }
    let p = PathBuf::from(trimmed);
    if !p.exists() {
        return Err(format!("本地路径不存在：{trimmed}"));
    }
    if !p.is_dir() {
        if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
            let low = ext.to_ascii_lowercase();
            if BLOCKED_OPEN_EXTS.contains(&low.as_str()) {
                return Err(format!("安全限制：禁止通过 openPath 直接运行 .{low} 可执行/脚本文件"));
            }
        }
    }
    Ok(p)
}

pub fn open_local_path(path: &str) -> Result<(), String> {
    let valid = validate_local_path(path)?;
    let path_str = valid.to_string_lossy();
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let wide: Vec<u16> = path_str.encode_utf16().chain(std::iter::once(0)).collect();
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), wide.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    if (r as usize) <= 32 {
        return Err(format!("无法打开：{path}"));
    }
    Ok(())
}

fn require_perm(ok: bool, name: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("扩展未声明 {name} 权限（可导出清单开启 permissions 后重新导入）"))
    }
}

fn blocking_client(timeout_ms: u64) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_millis(timeout_ms.min(15_000)))
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .map_err(|e| e.to_string())
}

type HttpParts = (reqwest::Method, String, reqwest::header::HeaderMap, Option<String>, u64);

fn parse_http_req(p: &Value) -> Result<HttpParts, String> {
    let url = p.get("url").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("fetch 仅支持 http:// 或 https:// 地址".into());
    }
    let mstr = p.get("method").and_then(|x| x.as_str()).unwrap_or("GET");
    let method = reqwest::Method::from_bytes(mstr.as_bytes()).map_err(|_| format!("不支持的 HTTP 方法: {mstr}"))?;
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(obj) = p.get("headers").and_then(|x| x.as_object()) {
        for (k, v) in obj {
            let val = v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string());
            let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|_| format!("非法请求头名: {k}"))?;
            let hv = reqwest::header::HeaderValue::from_str(&val).map_err(|_| format!("非法请求头值: {k}"))?;
            headers.insert(name, hv);
        }
    }
    let body = p.get("body").and_then(|x| x.as_str()).map(|s| s.to_string());
    let timeout_ms = p.get("timeoutMs").and_then(|x| x.as_u64()).unwrap_or(15000).clamp(1000, 120_000);
    Ok((method, url, headers, body, timeout_ms))
}

fn headers_to_json(h: &reqwest::header::HeaderMap) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in h.iter() {
        if let Ok(s) = v.to_str() {
            m.insert(k.as_str().to_string(), Value::String(s.to_string()));
        }
    }
    Value::Object(m)
}

fn extract_ai_text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    if let Some(arr) = v.as_array() {
        let mut out = String::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                out.push_str(t);
            }
        }
        return out;
    }
    String::new()
}

fn read_storage(dir: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(dir.join("data.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn proc_run(cmd: &str, args: &[String], timeout_ms: u64) -> Result<Value, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let stamp = state().counter.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir().join(format!("cliplens-ext-{stamp}"));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let out_path = tmp_dir.join("out.txt");
    let err_path = tmp_dir.join("err.txt");
    let out_f = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
    let err_f = std::fs::File::create(&err_path).map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_f))
        .stderr(Stdio::from(err_f))
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| format!("启动命令失败: {e}"))?;

    let start = Instant::now();
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) => {
                if start.elapsed() > Duration::from_millis(timeout_ms) {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break -1;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => return Err(format!("等待命令结束失败: {e}")),
        }
    };
    let read_cap = |p: &PathBuf| -> String {
        std::fs::read(p).map(|b| String::from_utf8_lossy(&b[..b.len().min(65536)]).to_string()).unwrap_or_default()
    };
    let stdout = read_cap(&out_path);
    let stderr = read_cap(&err_path);
    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(json!({ "code": code, "stdout": stdout, "stderr": stderr, "timedOut": timed_out }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_env(dir: PathBuf) -> Arc<ScriptEnv> {
        let now = Instant::now();
        Arc::new(ScriptEnv {
            ext_id: "unit-test".into(),
            ext_dir: dir,
            input: json!({ "text": "hello", "fullText": "hello world", "app": "notepad.exe" }),
            options: json!({ "prefix": ">>" }),
            permissions: Permissions { network: false, clipboard: false, open_url: false, shell: false },
            cancel: Arc::new(AtomicBool::new(false)),
            deadline: now + Duration::from_secs(20),
        })
    }

    #[test]
    fn inline_script_runs_and_reads_input_options() {
        let dir = std::env::temp_dir().join(format!("cl-ext-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = test_env(dir);
        let out = execute(env, Some("return options.prefix + input.text.toUpperCase();"), None, "run", 5000, 32).unwrap();
        assert_eq!(out, Value::String(">>HELLO".into()));
    }

    #[test]
    fn main_js_register_and_utf8_helper_work() {
        let dir = std::env::temp_dir().join(format!("cl-ext-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let main_js = r#"
            function b64(s) {
                const bytes = new TextEncoder().encode(s);
                return Array.from(bytes).map(b => b.toString(16).padStart(2, '0')).join('');
            }
            register('enc', function(input) { return b64(input.text); });
        "#;
        let env = test_env(dir);
        let out = execute(env, None, Some(main_js), "enc", 5000, 32).unwrap();
        assert_eq!(out, Value::String("68656c6c6f".into()));
    }

    #[test]
    fn infinite_loop_is_interrupted_by_deadline() {
        let dir = std::env::temp_dir().join(format!("cl-ext-test3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = test_env(dir);
        let t0 = Instant::now();
        let err = execute(env, Some("while (true) {}"), None, "run", 1000, 32).unwrap_err();
        assert!(t0.elapsed() < Duration::from_secs(6), "interrupt took too long: {:?}", t0.elapsed());
        assert!(err.contains("超时") || err.contains("中断") || err.contains("取消"), "unexpected err: {err}");
    }

    #[test]
    fn async_promise_and_permission_denied_are_rejected() {
        let dir = std::env::temp_dir().join(format!("cl-ext-test4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = test_env(dir.clone());
        let err = execute(env, Some("return Promise.resolve(1);"), None, "run", 5000, 32).unwrap_err();
        assert!(err.contains("同步"), "expected sync hint, got: {err}");

        let env2 = test_env(dir);
        let err2 = execute(env2, Some("cliplens.copy('x'); return 1;"), None, "run", 5000, 32).unwrap_err();
        assert!(err2.contains("clipboard") || err2.contains("权限"), "expected permission error, got: {err2}");
    }

    #[test]
    fn storage_persists_to_extension_data_json() {
        let dir = std::env::temp_dir().join(format!("cl-ext-test5-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = test_env(dir.clone());
        let out = execute(env, Some("cliplens.storage.set('count', 42); return cliplens.storage.get('count');"), None, "run", 5000, 32).unwrap();
        assert_eq!(out, json!(42));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("data.json")).unwrap()).unwrap();
        assert_eq!(saved.get("count"), Some(&json!(42)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_local_path_blocks_unc_uri_and_executables() {
        assert!(validate_local_path("\\\\evil\\share\\file.txt").is_err());
        assert!(validate_local_path("//evil/share/file.txt").is_err());
        assert!(validate_local_path("ms-msdt:/id").is_err());
        assert!(validate_local_path("file:///C:/Windows/win.ini").is_err());

        let dir = std::env::temp_dir().join(format!("cl-openpath-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bat = dir.join("evil.bat");
        let txt = dir.join("ok.txt");
        std::fs::write(&bat, "@echo off").unwrap();
        std::fs::write(&txt, "hello").unwrap();

        assert!(validate_local_path(bat.to_str().unwrap()).is_err());
        assert!(validate_local_path(txt.to_str().unwrap()).is_ok());
        assert!(validate_local_path(dir.to_str().unwrap()).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn console_log_is_captured_in_execute_with_logs() {
        let dir = std::env::temp_dir().join(format!("cl-ext-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = test_env(dir.clone());
        let out = execute_with_logs(
            env,
            Some("console.log('step', 1); console.warn('careful'); return input.text + '!';"),
            None,
            "run",
            5000,
            32,
        )
        .unwrap();
        assert_eq!(out.value, json!("hello!"));
        assert_eq!(out.logs.len(), 2);
        assert!(out.logs[0].contains("[LOG] step 1"));
        assert!(out.logs[1].contains("[WARN] careful"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
