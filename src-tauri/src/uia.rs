//! Windows UI Automation (UIA) selection reader + browser URL reader.
//!
//! Runs on the dedicated `capture_worker` thread with a cached STA COM session
//! and a single `IUIAutomation` instance:
//! - Primary selection capture via `IUIAutomationTextPattern::GetSelection()`:
//!   zero clipboard touch, millisecond latency, no Win+V history pollution.
//! - Fallback remains simulated Ctrl+C in `hook.rs` for apps that do not expose
//!   TextPattern (e.g. legacy Win32 controls, custom canvas editors, games).
//! - Best-effort browser address bar URL extraction for domain-based extension rules.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationValuePattern,
    TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId,
    UIA_TextPatternId, UIA_ValuePatternId,
};

const BROWSER_EXES: &[&str] = &[
    "msedge.exe",
    "chrome.exe",
    "brave.exe",
    "vivaldi.exe",
    "opera.exe",
    "firefox.exe",
    "arc.exe",
    "chromium.exe",
    "360chrome.exe",
    "360se.exe",
    "qqbrowser.exe",
];

pub struct UiaSession {
    com_inited: bool,
    auto: Option<IUIAutomation>,
}

impl UiaSession {
    pub fn new() -> Self {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let com_inited = hr.is_ok();
            let auto: Option<IUIAutomation> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
            Self { com_inited, auto }
        }
    }

    /// Try to read currently selected text from the focused UI element via UIA TextPattern.
    /// Returns `None` when the app does not expose TextPattern or has no non-empty selection.
    pub fn try_read_selection(&self) -> Option<String> {
        let auto = self.auto.as_ref()?;
        unsafe {
            let focused = auto.GetFocusedElement().ok()?;
            let pattern: IUIAutomationTextPattern =
                focused.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let ranges = pattern.GetSelection().ok()?;
            let count = ranges.Length().ok()?;
            if count <= 0 {
                return None;
            }
            let mut out = String::new();
            let limit = count.min(32);
            for i in 0..limit {
                if let Ok(range) = ranges.GetElement(i) {
                    if let Ok(bstr) = range.GetText(40_000) {
                        let s = bstr.to_string();
                        if !s.is_empty() {
                            if !out.is_empty() {
                                out.push('\n');
                            }
                            out.push_str(&s);
                        }
                    }
                }
            }
            if out.trim().is_empty() {
                None
            } else {
                Some(out)
            }
        }
    }

    /// Best-effort read of the active tab URL when the foreground app is a known browser.
    pub fn try_read_browser_url(&self, hwnd_raw: isize, exe: &str) -> Option<String> {
        if hwnd_raw == 0 || !is_browser_exe(exe) {
            return None;
        }
        let auto = self.auto.as_ref()?;
        unsafe {
            let root = auto.ElementFromHandle(HWND(hwnd_raw as *mut _)).ok()?;
            let cond = auto
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_EditControlTypeId.0),
                )
                .ok()?;
            let edits = root.FindAll(TreeScope_Descendants, &cond).ok()?;
            let len = edits.Length().ok()?.min(24);
            for i in 0..len {
                let Ok(el) = edits.GetElement(i) else { continue };
                let Ok(val_pat) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) else {
                    continue;
                };
                let Ok(raw) = val_pat.CurrentValue() else { continue };
                let s = raw.to_string();
                if let Some(norm) = normalize_browser_url(&s) {
                    return Some(norm);
                }
            }
            None
        }
    }
}

impl Drop for UiaSession {
    fn drop(&mut self) {
        // Drop COM interface before uninitializing COM.
        self.auto = None;
        if self.com_inited {
            unsafe { CoUninitialize() };
        }
    }
}

pub fn is_browser_exe(exe: &str) -> bool {
    BROWSER_EXES.iter().any(|b| b.eq_ignore_ascii_case(exe))
}

/// Normalize address bar value into an `http(s)://...` URL if it looks like a web address.
pub fn normalize_browser_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 4096 || s.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        if extract_domain(s).is_some() {
            return Some(s.to_string());
        }
        return None;
    }
    // Chrome/Edge hide `https://` in the address bar (e.g. `github.com/tauri-apps/tauri`).
    if s.contains("://") {
        return None;
    }
    let host_part = s.split('/').next().unwrap_or("");
    let host_only = host_part.split(':').next().unwrap_or("");
    if host_only == "localhost"
        || (host_only.contains('.')
            && !host_only.starts_with('.')
            && !host_only.ends_with('.')
            && host_only
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'))
    {
        return Some(format!("https://{s}"));
    }
    None
}

/// Extract lowercase hostname (without port) from an `http(s)://` URL.
pub fn extract_domain(url: &str) -> Option<String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?.trim_start_matches('[')
    } else {
        host_port.split(':').next()?
    };
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() {
        None
    } else {
        Some(h)
    }
}

/// Domain matcher: `github.com` matches `github.com` and `gist.github.com`,
/// but not `evilgithub.com`.
pub fn domain_matches(current_domain: &str, rule: &str) -> bool {
    let d = current_domain.trim().to_ascii_lowercase();
    let r = rule
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim_start_matches("*.")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if d.is_empty() || r.is_empty() {
        return false;
    }
    d == r || d.ends_with(&format!(".{r}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_extract_domain_work() {
        assert_eq!(
            normalize_browser_url("github.com/tauri-apps/tauri"),
            Some("https://github.com/tauri-apps/tauri".into())
        );
        assert_eq!(
            normalize_browser_url("https://www.zhihu.com/question/123?a=1"),
            Some("https://www.zhihu.com/question/123?a=1".into())
        );
        assert_eq!(normalize_browser_url("not a url"), None);
        assert_eq!(normalize_browser_url("edge://settings"), None);

        assert_eq!(extract_domain("https://Sub.GitHub.com:443/x"), Some("sub.github.com".into()));
        assert_eq!(extract_domain("http://127.0.0.1:8080/api"), Some("127.0.0.1".into()));
    }

    #[test]
    fn domain_matching_handles_subdomains_safely() {
        assert!(domain_matches("github.com", "github.com"));
        assert!(domain_matches("gist.github.com", "github.com"));
        assert!(domain_matches("gist.github.com", "*.github.com"));
        assert!(!domain_matches("evilgithub.com", "github.com"));
        assert!(!domain_matches("", "github.com"));
    }
}
