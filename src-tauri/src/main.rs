//! Awan Drive desktop app: a window with the drive list and setup dialog, a tray icon, and the
//! commands the window calls. All real work is in the `awan-core` crate.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

use awan_core::error::{AppError, Result};
use awan_core::rclone::Rclone;
use awan_core::secrets::KeyringStore;
use awan_core::ssh::SshManager;
use awan_core::terminal::LocalTerminals;
use awan_core::{Core, Paths};
use serde::Serialize;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

/// The core, or why it could not start (e.g. the rclone binary is missing).
pub struct AppState(pub std::result::Result<Arc<Core>, AppError>);

impl AppState {
    pub fn core(&self) -> Result<Arc<Core>> {
        self.0.clone()
    }
}

/// Label of the one terminal window; its tabs hold every terminal session.
pub const TERMINAL_WINDOW: &str = "terminal";

/// Saved SSH hosts and every terminal session, SSH or local. Independent of the core, so
/// terminals work even when rclone is missing.
pub struct TerminalState {
    pub ssh: Arc<SshManager>,
    pub local: Arc<LocalTerminals>,
}

impl TerminalState {
    pub fn session_count(&self) -> usize {
        self.ssh.session_count() + self.local.session_count()
    }

    pub fn close_owned_by(&self, owner: &str) {
        self.ssh.close_owned_by(owner);
        self.local.close_owned_by(owner);
    }

    pub fn close_all(&self) {
        self.ssh.close_all();
        self.local.close_all();
    }
}

/// Sent to the window when quitting was held back, so it can ask the user what to do.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuitBlocked {
    /// Files written to a drive that have not been uploaded yet.
    pending_uploads: u64,
    /// A program still has files open on a drive.
    in_use: bool,
    /// Terminal sessions (SSH or local) still open.
    ssh_sessions: usize,
}

fn init_core(app: &AppHandle) -> Result<Arc<Core>> {
    let dir = |result: tauri::Result<std::path::PathBuf>| result.map_err(|err| AppError::new("io", err.to_string()));
    let paths = Paths {
        config_dir: dir(app.path().app_config_dir())?,
        cache_dir: dir(app.path().app_cache_dir())?.join("drives"),
        log_dir: dir(app.path().app_log_dir())?,
    };
    let resources = app.path().resource_dir().ok();
    let rclone = Rclone::locate(resources.as_deref())
        .ok_or_else(|| AppError::new("rclone_missing", "rclone was not found in the app's folder"))?;
    Ok(Arc::new(Core::new(paths, rclone, Box::new(KeyringStore::new()))?))
}

pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Unmount everything and exit. Without `force`, quitting is held back while terminal sessions
/// are open (the window closes them with `term_close_all` once the user agrees), uploads are
/// pending, or a drive is in use; the window is shown and told why.
pub fn quit(app: &AppHandle, force: bool) {
    let app = app.clone();
    std::thread::spawn(move || {
        let sessions = app.state::<TerminalState>().session_count();
        if !force && sessions > 0 {
            show_main(&app);
            let _ = app.emit("quit-blocked", QuitBlocked { pending_uploads: 0, in_use: false, ssh_sessions: sessions });
            return;
        }
        if let Ok(core) = app.state::<AppState>().core() {
            let pending_uploads = if force { 0 } else { core.pending_uploads() };
            let failures = if pending_uploads > 0 { Vec::new() } else { core.shutdown(force) };
            if !force && (pending_uploads > 0 || !failures.is_empty()) {
                show_main(&app);
                let _ = app.emit("quit-blocked", QuitBlocked { pending_uploads, in_use: !failures.is_empty(), ssh_sessions: 0 });
                let _ = app.emit("drives-changed", ());
                return;
            }
        }
        app.state::<TerminalState>().close_all();
        app.exit(0);
    });
}

/// The tray menu entries, kept so their text can follow the language chosen in the window.
pub struct TrayItems {
    show: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

impl TrayItems {
    /// Label the entries in `lang` ("en" or "id"; anything else falls back to English).
    pub fn set_language(&self, lang: &str) -> tauri::Result<()> {
        let (show, quit) = match lang {
            "id" => ("Buka Awan Drive", "Keluar"),
            _ => ("Open Awan Drive", "Quit"),
        };
        self.show.set_text(show)?;
        self.quit.set_text(quit)
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    // English until the window says otherwise (it sends its language as soon as it loads).
    let show = MenuItem::with_id(app, "show", "Open Awan Drive", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit_item])?;
    let mut tray = TrayIconBuilder::with_id("main").tooltip("Awan Drive").menu(&menu).on_menu_event(
        |app, event| match event.id.as_ref() {
            "show" => show_main(app),
            "quit" => quit(app, false),
            _ => {}
        },
    );
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(TrayItems { show, quit: quit_item });
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // Must be the first plugin: a second launch only brings the running app to the front.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let core = init_core(&handle);
            app.manage(AppState(core.clone()));
            let config_dir = handle.path().app_config_dir().unwrap_or_else(|_| std::env::temp_dir().join("awan-drive"));
            app.manage(TerminalState {
                ssh: Arc::new(SshManager::new(&config_dir, awan_core::ssh_config::default_path(), Box::new(KeyringStore::new()))),
                local: Arc::default(),
            });
            build_tray(&handle)?;

            // Started at login ("--hidden"): stay in the tray. Started by the user: show the window.
            if !std::env::args().any(|arg| arg == "--hidden") {
                show_main(&handle);
            }
            if let Ok(core) = core {
                std::thread::spawn(move || {
                    core.mount_auto();
                    let _ = handle.emit("drives-changed", ());
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing the main window keeps the drives mounted; the app lives on in the tray.
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                api.prevent_close();
                let _ = window.hide();
            }
            // The terminal window takes its sessions along.
            WindowEvent::Destroyed if window.label() != "main" => {
                window.state::<TerminalState>().close_owned_by(window.label());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::startup_error,
            commands::platform_info,
            commands::list_drives,
            commands::list_buckets,
            commands::check_bucket,
            commands::mirror_space,
            commands::save_drive,
            commands::delete_drive,
            commands::mount_drive,
            commands::unmount_drive,
            commands::sync_drive,
            commands::open_drive,
            commands::open_website,
            commands::get_autostart,
            commands::set_autostart,
            commands::quit_app,
            commands::set_language,
            commands::list_hosts,
            commands::save_host,
            commands::delete_host,
            commands::forget_host_key,
            commands::import_ssh_config,
            commands::export_ssh_config,
            commands::open_terminal,
            commands::ssh_open,
            commands::local_open,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_close_all,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Awan Drive");
}
