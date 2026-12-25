use std::ptr;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Ole::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

// GDI-object formats are handles (or structs holding handles), not plain global
// memory blocks, so they cannot be snapshotted as raw bytes. They are skipped
// (the rest of the clipboard is still preserved); a clipboard holding *only* such
// formats is treated as unsnapshottable.
const GDI_FORMATS: [u32; 4] = [
    CF_BITMAP as u32,
    CF_METAFILEPICT as u32,
    CF_PALETTE as u32,
    CF_ENHMETAFILE as u32,
];

fn is_pseudo_format(fmt: u32) -> bool {
    GDI_FORMATS.contains(&fmt)
        || fmt == 0x0080 // CF_OWNERDISPLAY
        || (0x0082..=0x008E).contains(&fmt) // CF_DSPBITMAP .. CF_DSPENHMETAFILE
        || (0x0300..=0x03FF).contains(&fmt) // CF_GDIOBJFIRST .. CF_GDIOBJLAST
}

fn open_retry() -> bool {
    for _ in 0..15 {
        unsafe {
            if OpenClipboard(ptr::null_mut()) != 0 {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

pub struct Snapshot {
    pub formats: Vec<(u32, Vec<u8>)>,
    /// Formats that were present but could not be captured losslessly.
    pub skipped: Vec<u32>,
}

/// Clipboard snapshot. GDI/pseudo formats are skipped and reported in `skipped`.
/// Returns Err only when no format could be captured (e.g. clipboard holds only
/// GDI objects), so the caller can skip the capture instead of clobbering it.
pub fn snapshot() -> Result<Snapshot, String> {
    if !open_retry() {
        return Err("OpenClipboard failed".into());
    }
    let mut out: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut skipped: Vec<u32> = Vec::new();
    let mut had_formats = false;
    unsafe {
        let mut fmt = EnumClipboardFormats(0);
        while fmt != 0 {
            had_formats = true;
            if is_pseudo_format(fmt) {
                skipped.push(fmt);
            } else {
                let h = GetClipboardData(fmt);
                if h.is_null() {
                    skipped.push(fmt);
                } else {
                    let size = GlobalSize(h);
                    let p = GlobalLock(h);
                    if p.is_null() || size == 0 {
                        if !p.is_null() {
                            GlobalUnlock(h);
                        }
                        skipped.push(fmt);
                    } else {
                        let bytes = std::slice::from_raw_parts(p as *const u8, size).to_vec();
                        GlobalUnlock(h);
                        out.push((fmt, bytes));
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }
        CloseClipboard();
    }
    if had_formats && out.is_empty() {
        return Err(format!(
            "clipboard only holds unsnapshottable formats: {:?}",
            skipped
        ));
    }
    Ok(Snapshot { formats: out, skipped })
}

pub fn restore(snap: &Snapshot) -> bool {
    if !open_retry() {
        return false;
    }
    unsafe {
        EmptyClipboard();
        for (fmt, bytes) in &snap.formats {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() {
                continue;
            }
            let p = GlobalLock(h);
            if p.is_null() {
                GlobalFree(h);
                continue;
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            GlobalUnlock(h);
            if SetClipboardData(*fmt, h).is_null() {
                GlobalFree(h);
            }
        }
        CloseClipboard();
    }
    true
}

pub fn read_text() -> Option<String> {
    if !open_retry() {
        return None;
    }
    let mut result = None;
    unsafe {
        let h = GetClipboardData(CF_UNICODETEXT as u32);
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut len = 0usize;
                while *p.add(len) != 0 {
                    len += 1;
                    if len > 4_000_000 {
                        break;
                    }
                }
                result = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
                GlobalUnlock(h as HANDLE);
            }
        }
        CloseClipboard();
    }
    result
}

pub fn set_text(text: &str) -> bool {
    if !open_retry() {
        return false;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if h.is_null() {
            CloseClipboard();
            return false;
        }
        let p = GlobalLock(h);
        if p.is_null() {
            GlobalFree(h);
            CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), p as *mut u16, wide.len());
        GlobalUnlock(h);
        let ok = !SetClipboardData(CF_UNICODETEXT as u32, h).is_null();
        if !ok {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

pub fn seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn send_key_combo(vk: u16) -> u32 {
    unsafe {
        let mk = |vk: u16, up: bool| -> INPUT {
            let mut i: INPUT = std::mem::zeroed();
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki.wVk = vk;
            if up {
                i.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
            }
            i
        };
        let mut inputs = [mk(VK_CONTROL, false), mk(vk, false), mk(vk, true), mk(VK_CONTROL, true)];
        SendInput(4, inputs.as_mut_ptr(), std::mem::size_of::<INPUT>() as i32)
    }
}

pub fn send_ctrl_c() -> u32 {
    send_key_combo(0x43)
}

pub fn send_ctrl_v() -> u32 {
    send_key_combo(0x56)
}

/// Put text on clipboard and paste it back into the app that had focus.
pub fn paste_text(text: &str) -> Result<(), String> {
    if !set_text(text) {
        return Err("写入剪贴板失败".into());
    }
    std::thread::sleep(Duration::from_millis(80));
    let sent = send_ctrl_v();
    if sent != 4 {
        return Err(format!("模拟粘贴按键失败（SendInput={sent}）"));
    }
    Ok(())
}
