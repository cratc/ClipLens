use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static LOG_LOCK: Mutex<()> = Mutex::new(());

fn log_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CLIPLENS_DIAG_DIR") {
        return PathBuf::from(dir);
    }
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(appdata).join("ClipLens")
}

/// Append a diagnostic line to `%APPDATA%\ClipLens\cliplens.log` (rotates at 512KB).
/// Only called on low-frequency events (selection capture, toolbar show, action run).
pub fn log(msg: impl AsRef<str>) {
    let _g = LOG_LOCK.lock().unwrap();
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("cliplens.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 512 * 1024 {
            let _ = std::fs::rename(&path, dir.join("cliplens.log.1"));
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        let _ = writeln!(
            f,
            "[{:02}:{:02}:{:02}.{:03}] {}",
            st.wHour, st.wMinute, st.wSecond, st.wMilliseconds, msg.as_ref()
        );
    }
}
