#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod ai;
mod clipboard;
mod config;
mod diag;
mod hook;
mod md5;
mod state;
mod win;

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Manager;

use state::{AppState, APP};

fn main() {
    tauri::Builder::default()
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
                pending_toolbar: Mutex::new(None),
                pending_bubble: Mutex::new(None),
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
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        win::ensure_settings(tray.app_handle());
                    }
                })
                .build(app)?;

            config::spawn_watcher(config_path);
            hook::start();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            win::toolbar_show,
            win::toolbar_hide,
            win::toolbar_take,
            win::bubble_show,
            win::bubble_hide,
            win::bubble_pin,
            win::bubble_ready,
            ai::ai_get_session,
            ai::ai_ready,
            ai::ai_send,
            ai::ai_stop,
            ai::ai_regenerate
        ])
        .run(tauri::generate_context!())
        .expect("error while running ClipLens");
}
