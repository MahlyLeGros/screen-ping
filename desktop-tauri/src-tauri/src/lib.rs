//! Screen Ping desktop receiver on Tauri 2.
//!
//! The Rust side replaces Electron's main process (desktop/main). The pages
//! are desktop/renderer, unchanged: `bridge.js` gives them the same
//! `window.electronAPI` / `window.desktopAPI` the Electron preload did.

mod app;
mod displays;
mod host;
mod ipc;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod migrate;
#[cfg(windows)]
mod win32;

use app::App;
use screenping_core::settings::PRODUCTION_SERVER_URL;
use screenping_core::{SecretBox, SettingsStore};
use std::sync::Arc;
use tauri::{Manager, RunEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

pub(crate) fn apply_autostart(handle: &tauri::AppHandle, enabled: bool) {
    // Only installed builds register at login (Electron: app.isPackaged).
    if cfg!(debug_assertions) {
        return;
    }
    let launcher = handle.autolaunch();
    let _ = if enabled { launcher.enable() } else { launcher.disable() };
}

#[cfg(not(target_os = "macos"))]
fn secret_box() -> Arc<dyn SecretBox> {
    #[cfg(windows)]
    return Arc::new(win32::DpapiSecretBox);
    #[cfg(not(windows))]
    Arc::new(screenping_core::settings::PlainSecretBox)
}

/// screenping:// links that arrive before the app state exists (cold start).
#[cfg(target_os = "macos")]
static EARLY_URLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|handle, argv, _cwd| {
            if let Some(app) = handle.try_state::<Arc<App>>() {
                app.second_instance(&argv);
            }
        }))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![ipc::ipc_invoke, ipc::ipc_send])
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            let dir = handle.path().app_config_dir()?;
            #[cfg(target_os = "macos")]
            let store = SettingsStore::load_encrypted(dir.join("settings.json"), macos::settings_key()?)?;
            #[cfg(not(target_os = "macos"))]
            let store = SettingsStore::load(dir.join("settings.json"), secret_box());
            // macOS: a menu bar app (no Dock icon), like the Windows tray app.
            // Info.plist's LSUIElement does the same for installed builds; this
            // covers `tauri dev`. It is also what lets the overlay show above
            // fullscreen apps.
            #[cfg(target_os = "macos")]
            {
                tauri_app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                macos::prevent_app_nap();
            }
            #[cfg(windows)]
            if !cfg!(debug_assertions) {
                migrate::import_from_electron(&store, &dir);
                if let Ok(exe) = std::env::current_exe() {
                    win32::register_protocol(&exe.to_string_lossy());
                }
            }

            // Installed builds always use production; dev builds may point
            // elsewhere (Electron's USE_LOCAL_SERVER flag).
            let server = std::env::var("SCREENPING_SERVER_URL")
                .ok()
                .filter(|_| cfg!(debug_assertions))
                .unwrap_or_else(|| PRODUCTION_SERVER_URL.to_string());
            store.update(|s| s.server_url = server);

            let version = handle.package_info().version.to_string();
            // The core spawns tokio tasks: enter Tauri's runtime.
            let _guard = tauri::async_runtime::handle().inner().enter();
            let app = App::new(handle.clone(), store.clone(), version);
            tauri_app.manage(app.clone());

            apply_autostart(&handle, store.get().launch_at_login);
            app.create_overlay_windows()?;
            tauri::async_runtime::spawn(app.clone().bootstrap());
            app.init_updater();
            let args: Vec<String> = std::env::args().collect();
            app.handle_protocol_args(&args);
            #[cfg(target_os = "macos")]
            {
                let early = std::mem::take(&mut *EARLY_URLS.lock().unwrap());
                if !early.is_empty() {
                    app.handle_protocol_args(&early);
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Screen Ping")
        .run(|_handle, event| {
            // macOS hands screenping:// links over as an Apple Event, not argv.
            #[cfg(target_os = "macos")]
            if let RunEvent::Opened { urls } = &event {
                let urls: Vec<String> = urls.iter().map(|u| u.to_string()).collect();
                match _handle.try_state::<Arc<App>>() {
                    Some(app) => {
                        app.handle_protocol_args(&urls);
                    }
                    None => EARLY_URLS.lock().unwrap().extend(urls),
                }
            }
            // Keep running in the tray when windows close; "Quit" calls exit().
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}
