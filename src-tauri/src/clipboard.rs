use std::ptr;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Ole::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

// Cap clipboard snapshot size so huge images/buffers do not cause memory spikes or hangs.
const MAX_SNAPSHOT_FORMAT_BYTES: usize = 32 * 1024 * 1024;
const MAX_SNAPSHOT_TOTAL_BYTES: usize = 64 * 1024 * 1024;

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
    let mut total_bytes = 0usize;
    let mut oversized = false;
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
                    if size == 0 {
                        skipped.push(fmt);
                    } else if size > MAX_SNAPSHOT_FORMAT_BYTES || total_bytes.saturating_add(size) > MAX_SNAPSHOT_TOTAL_BYTES {
                        oversized = true;
                        skipped.push(fmt);
                    } else {
                        let p = GlobalLock(h);
                        if p.is_null() {
                            skipped.push(fmt);
                        } else {
                            let bytes = std::slice::from_raw_parts(p as *const u8, size).to_vec();
                            GlobalUnlock(h);
                            total_bytes = total_bytes.saturating_add(size);
                            out.push((fmt, bytes));
                        }
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }
        CloseClipboard();
    }
    if oversized {
        return Err("clipboard data exceeds snapshot size limit (skipping to preserve user data)".into());
    }
    if had_formats && out.is_empty() {
        return Err(format!(
            "clipboard only holds unsnapshottable formats: {:?}",
            skipped
        ));
    }
    Ok(Snapshot { formats: out, skipped })
}

fn register_clip_format(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

/// Mark a restored clipboard entry so Windows Win+V history / cloud sync / monitors
/// do not record the temporary selection restore as a brand-new user copy.
unsafe fn mark_ignore_history() {
    use std::sync::OnceLock;
    static EXCLUDE_MONITOR: OnceLock<u32> = OnceLock::new();
    static CAN_HISTORY: OnceLock<u32> = OnceLock::new();
    static CAN_CLOUD: OnceLock<u32> = OnceLock::new();

    let fmts = [
        *EXCLUDE_MONITOR.get_or_init(|| register_clip_format("ExcludeClipboardContentFromMonitorProcessing")),
        *CAN_HISTORY.get_or_init(|| register_clip_format("CanIncludeInClipboardHistory")),
        *CAN_CLOUD.get_or_init(|| register_clip_format("CanUploadToCloudClipboard")),
    ];
    for fmt in fmts {
        if fmt == 0 {
            continue;
        }
        let h = GlobalAlloc(GMEM_MOVEABLE, 4);
        if h.is_null() {
            continue;
        }
        let p = GlobalLock(h);
        if p.is_null() {
            GlobalFree(h);
            continue;
        }
        *(p as *mut u32) = 0;
        GlobalUnlock(h);
        if SetClipboardData(fmt, h).is_null() {
            GlobalFree(h);
        }
    }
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
        mark_ignore_history();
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

fn png_format() -> u32 {
    use std::sync::OnceLock;
    static PNG: OnceLock<u32> = OnceLock::new();
    *PNG.get_or_init(|| register_clip_format("PNG"))
}

fn is_image_format(fmt: u32, png: u32) -> bool {
    fmt == CF_BITMAP as u32
        || fmt == CF_DIB as u32
        || fmt == CF_DIBV5 as u32
        || (png != 0 && fmt == png)
}

/// True when the clipboard currently carries a bitmap/picture payload
/// (CF_BITMAP / CF_DIB / CF_DIBV5 / registered "PNG"). Callers use this to avoid
/// restoring an old snapshot over a fresh screenshot another app just wrote.
pub fn has_image() -> bool {
    if !open_retry() {
        return false;
    }
    let mut found = false;
    unsafe {
        let png = png_format();
        let mut fmt = EnumClipboardFormats(0);
        while fmt != 0 {
            if is_image_format(fmt, png) {
                found = true;
                break;
            }
            fmt = EnumClipboardFormats(fmt);
        }
        CloseClipboard();
    }
    found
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

/// Tag placed in `KEYBDINPUT.dwExtraInfo` for ClipLens's own simulated Ctrl+C / Ctrl+V,
/// so `hook::key_proc` ignores self-injected keys while still responding to keyboard input
/// injected by remote-control tools (e.g. RustDesk, StarDesk, RDP).
pub const SELF_INPUT_TAG: usize = 0x434C_4950; // "CLIP"

fn build_key_combo(vk: u16) -> [INPUT; 4] {
    unsafe {
        let mk = |vk: u16, up: bool| -> INPUT {
            let mut i: INPUT = std::mem::zeroed();
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki.wVk = vk;
            i.Anonymous.ki.dwExtraInfo = SELF_INPUT_TAG;
            if up {
                i.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
            }
            i
        };
        [mk(VK_CONTROL, false), mk(vk, false), mk(vk, true), mk(VK_CONTROL, true)]
    }
}

fn send_key_combo(vk: u16) -> u32 {
    unsafe {
        let mut inputs = build_key_combo(vk);
        SendInput(4, inputs.as_mut_ptr(), std::mem::size_of::<INPUT>() as i32)
    }
}

fn is_extended_modifier(vk: u16) -> bool {
    matches!(vk, VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN)
}

fn build_release_modifiers(vks: &[u16]) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(vks.len() + 2);
    let needs_mask = vks
        .iter()
        .any(|&vk| matches!(vk, VK_MENU | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN));
    unsafe {
        if needs_mask {
            // Send a harmless mask key so releasing a stuck Alt/Win does not
            // activate the window menu bar or Start menu.
            for up in [false, true] {
                let mut i: INPUT = std::mem::zeroed();
                i.r#type = INPUT_KEYBOARD;
                i.Anonymous.ki.wVk = VK_NONAME;
                i.Anonymous.ki.dwExtraInfo = SELF_INPUT_TAG;
                if up {
                    i.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
                }
                inputs.push(i);
            }
        }
        for &vk in vks {
            let mut i: INPUT = std::mem::zeroed();
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki.wVk = vk;
            i.Anonymous.ki.wScan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;
            i.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP
                | if is_extended_modifier(vk) { KEYEVENTF_EXTENDEDKEY } else { 0 };
            i.Anonymous.ki.dwExtraInfo = SELF_INPUT_TAG;
            inputs.push(i);
        }
    }
    inputs
}

/// Release modifier keys that were left stuck down (common with remote-control tools).
pub fn release_modifiers(vks: &[u16]) -> u32 {
    if vks.is_empty() {
        return 0;
    }
    let mut inputs = build_release_modifiers(vks);
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_mut_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_combo_tags_every_event_with_self_input_tag() {
        let inputs = build_key_combo(0x43);
        unsafe {
            assert_eq!(inputs[0].Anonymous.ki.wVk, VK_CONTROL);
            assert_eq!(inputs[0].Anonymous.ki.dwFlags, 0);
            assert_eq!(inputs[1].Anonymous.ki.wVk, 0x43);
            assert_eq!(inputs[1].Anonymous.ki.dwFlags, 0);
            assert_eq!(inputs[2].Anonymous.ki.wVk, 0x43);
            assert_eq!(inputs[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(inputs[3].Anonymous.ki.wVk, VK_CONTROL);
            assert_eq!(inputs[3].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            for inp in &inputs {
                assert_eq!(inp.r#type, INPUT_KEYBOARD);
                assert_eq!(inp.Anonymous.ki.dwExtraInfo, SELF_INPUT_TAG);
            }
        }
    }

    #[test]
    fn bitmap_formats_are_detected_as_images() {
        let png = 0xC123;
        for fmt in [CF_BITMAP as u32, CF_DIB as u32, CF_DIBV5 as u32, png] {
            assert!(is_image_format(fmt, png), "format {fmt:#x} should be an image");
        }
        assert!(!is_image_format(CF_UNICODETEXT as u32, png));
        assert!(!is_image_format(CF_HDROP as u32, png));
        // Before "PNG" is registered (returns 0), only the standard formats match.
        assert!(!is_image_format(0xC123, 0));
    }

    #[test]
    fn release_modifiers_tags_events_and_masks_alt_win() {
        let shift_only = build_release_modifiers(&[VK_RSHIFT]);
        assert_eq!(shift_only.len(), 1);
        unsafe {
            assert_eq!(shift_only[0].Anonymous.ki.wVk, VK_RSHIFT);
            assert_eq!(shift_only[0].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(shift_only[0].Anonymous.ki.dwExtraInfo, SELF_INPUT_TAG);
        }

        let with_alt = build_release_modifiers(&[VK_RMENU, VK_RCONTROL]);
        assert_eq!(with_alt.len(), 4);
        unsafe {
            assert_eq!(with_alt[0].Anonymous.ki.wVk, VK_NONAME);
            assert_eq!(with_alt[0].Anonymous.ki.dwFlags, 0);
            assert_eq!(with_alt[1].Anonymous.ki.wVk, VK_NONAME);
            assert_eq!(with_alt[1].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(with_alt[2].Anonymous.ki.wVk, VK_RMENU);
            assert_eq!(with_alt[2].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY);
            assert_eq!(with_alt[3].Anonymous.ki.wVk, VK_RCONTROL);
            assert_eq!(with_alt[3].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY);
            for inp in &with_alt {
                assert_eq!(inp.Anonymous.ki.dwExtraInfo, SELF_INPUT_TAG);
            }
        }
    }
}
