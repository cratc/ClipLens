#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod ai;
mod backup;
mod clipboard;
mod config;
mod diag;
mod ext;
mod ext_convert;
mod ext_js;
mod hook;
mod md5;
mod state;
mod tts;
mod uia;
mod win;

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Manager;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;

use state::{AppState, APP};

static INSTANCE_MUTEX: Mutex<usize> = Mutex::new(0);

/// Acquire a per-user single-instance mutex. Retries briefly so `app.restart()`
/// handoff completes cleanly. Returns `false` if another live instance owns it.
fn acquire_single_instance_lock() -> bool {
    let name: Vec<u16> = "Local\\ClipLens_SingleInstance_Mutex"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    for attempt in 0..12 {
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return true;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                if attempt < 11 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
                return false;
            }
            *INSTANCE_MUTEX.lock().unwrap() = h as usize;
            return true;
        }
    }
    false
}

pub(crate) fn release_single_instance_lock() {
    let mut g = INSTANCE_MUTEX.lock().unwrap();
    if *g != 0 {
        unsafe { CloseHandle(*g as _) };
        *g = 0;
    }
}

fn main() {
    if !acquire_single_instance_lock() {
        diag::log("another ClipLens instance is already running; exiting");
        return;
    }

    let builder = tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            let _ = APP.set(handle.clone());

            let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
            let dir = std::path::PathBuf::from(appdata).join("ClipLens");
            let _ = std::fs::create_dir_all(&dir);
            let config_path = dir.join("config.json");
            let cfg = config::load_or_create(&config_path);

            let http = reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(15))
                .build()
                .expect("failed to build http client");

            app.manage(AppState {
                config: Mutex::new(cfg),
                config_path: config_path.clone(),
                pending_text: Mutex::new(None),
                pending_app: Mutex::new(String::new()),
                pending_url: Mutex::new(String::new()),
                pending_hwnd: Mutex::new(0),
                pending_toolbar: Mutex::new(None),
                pending_bubble: Mutex::new(None),
                pending_memos: Mutex::new(HashMap::new()),
                memo_slots: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                http,
                counter: AtomicU64::new(1),
            });

            win::create_toolbar(app.handle())?;

            let settings_i = MenuItem::with_id(app, "settings", "设置", true, None::<&str>)?;
            let open_i = MenuItem::with_id(app, "openconfig", "打开配置文件", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出 ClipLens", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&settings_i, &open_i, &PredefinedMenuItem::separator(app)?, &quit_i],
            )?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("ClipLens 划词助手")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "settings" => win::ensure_settings(app),
                    "openconfig" => actions::open_config_file(),
                    "quit" => {
                        release_single_instance_lock();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        win::ensure_settings(tray.app_handle());
                    }
                })
                .build(app)?;

            ext::init_and_seed();
            config::spawn_watcher(config_path);
            hook::start();
            Ok(())
        });

    #[cfg(debug_assertions)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        actions::get_config,
        actions::save_config,
        actions::open_config_file,
        actions::set_autostart,
        actions::run_action,
        actions::copy_text,
        actions::show_toast,
        actions::test_translate,
        actions::get_userscript,
        actions::diag_log,
        actions::get_pending_text,
        actions::test_set_selection,
        backup::export_config_zip,
        backup::import_config_zip,
        backup::restart_cliplens,
        win::toolbar_show,
        win::toolbar_hide,
        win::toolbar_take,
        win::bubble_show,
        win::bubble_hide,
        win::bubble_pin,
        win::bubble_ready,
        win::open_settings,
        win::memo_take,
        tts::speech_ready,
        tts::speech_state,
        tts::speak_status,
        ai::ai_get_session,
        ai::ai_ready,
        ai::ai_send,
        ai::ai_stop,
        ai::ai_regenerate,
        ai::ai_replace_selection,
        ext::run_extension_action,
        ext::list_extensions,
        ext::reload_extensions,
        ext::set_extension_enabled,
        ext::save_extension_options,
        ext::import_extension_zip,
        ext::import_extension_folder,
        ext::install_extension_url,
        ext::install_inline_extension,
        ext::update_extension_source,
        ext::delete_extension,
        ext::export_extension,
        ext::open_extensions_folder,
        ext::open_extension_folder,
        ext::save_extension_manifest,
        ext::restore_builtin_extensions,
        ext::test_run_extension,
        ext::generate_extension_with_ai
    ]);

    #[cfg(not(debug_assertions))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        actions::get_config,
        actions::save_config,
        actions::open_config_file,
        actions::set_autostart,
        actions::run_action,
        actions::copy_text,
        actions::show_toast,
        actions::test_translate,
        actions::get_userscript,
        actions::diag_log,
        actions::get_pending_text,
        backup::export_config_zip,
        backup::import_config_zip,
        backup::restart_cliplens,
        win::toolbar_show,
        win::toolbar_hide,
        win::toolbar_take,
        win::bubble_show,
        win::bubble_hide,
        win::bubble_pin,
        win::bubble_ready,
        win::open_settings,
        win::memo_take,
        tts::speech_ready,
        tts::speech_state,
        tts::speak_status,
        ai::ai_get_session,
        ai::ai_ready,
        ai::ai_send,
        ai::ai_stop,
        ai::ai_regenerate,
        ai::ai_replace_selection,
        ext::run_extension_action,
        ext::list_extensions,
        ext::reload_extensions,
        ext::set_extension_enabled,
        ext::save_extension_options,
        ext::import_extension_zip,
        ext::import_extension_folder,
        ext::install_extension_url,
        ext::install_inline_extension,
        ext::update_extension_source,
        ext::delete_extension,
        ext::export_extension,
        ext::open_extensions_folder,
        ext::open_extension_folder,
        ext::save_extension_manifest,
        ext::restore_builtin_extensions,
        ext::test_run_extension,
        ext::generate_extension_with_ai
    ]);

    builder
        .run(tauri::generate_context!())
        .expect("error while running ClipLens");
}
