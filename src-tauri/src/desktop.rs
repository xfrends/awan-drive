//! The desktop app: a window with the drive list and setup dialog, a window per terminal, host and
//! database, a tray icon, and the commands only the desktop has.

use crate::commands::{self, blocking};
use crate::TerminalState;
use awan_core::config::{Connection, Drive};
use awan_core::db::{DbConnections, DbQueries};
use awan_core::error::{AppError, Result};
use awan_core::files::Listing;
use awan_core::mirror::MirrorSpace;
use awan_core::platform::PlatformInfo;
use awan_core::rclone::Rclone;
use awan_core::secrets::KeyringStore;
use awan_core::net::remote::{HostInput, HostView, Remote};
use awan_core::net::share::{self, Selection, Shared};
use awan_core::ssh::{ImportSummary, SshManager};
use awan_core::storage::FileStorage;
use awan_core::terminal::{TermEvent, TermSink};
use awan_core::{Core, DriveInput, DriveView, Paths};
use serde::Serialize;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;

/// The core, or why it could not start (e.g. the rclone binary is missing).
pub struct AppState(pub std::result::Result<Arc<Core>, AppError>);

impl AppState {
    pub fn core(&self) -> Result<Arc<Core>> {
        self.0.clone()
    }
}

/// Label of the one terminal window; its tabs hold every terminal session.
pub const TERMINAL_WINDOW: &str = "terminal";

/// Label prefix of file windows: one window per browsed host, `files-<hex>`.
pub const FILES_WINDOW_PREFIX: &str = "files-";
/// Label prefix of database windows: one window per opened connection, `db-<hex>`.
pub const DB_WINDOW_PREFIX: &str = "db-";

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
    /// File transfers still running.
    transfers: usize,
    /// Database windows with changes not yet committed.
    db_changes: usize,
    /// Database windows still running something.
    db_busy: usize,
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
        let terminals = app.state::<TerminalState>();
        let (sessions, transfers) = (terminals.session_count(), terminals.files.transfer_count());
        let databases = terminals.dbs.unfinished();
        if !force && sessions + transfers + databases.changes + databases.busy > 0 {
            show_main(&app);
            let blocked = QuitBlocked { pending_uploads: 0, in_use: false, ssh_sessions: sessions, transfers, db_changes: databases.changes, db_busy: databases.busy };
            let _ = app.emit("quit-blocked", blocked);
            return;
        }
        if let Ok(core) = app.state::<AppState>().core() {
            let pending_uploads = if force { 0 } else { core.pending_uploads() };
            let failures = if pending_uploads > 0 { Vec::new() } else { core.shutdown(force) };
            if !force && (pending_uploads > 0 || !failures.is_empty()) {
                show_main(&app);
                let _ = app.emit("quit-blocked", QuitBlocked { pending_uploads, in_use: !failures.is_empty(), ssh_sessions: 0, transfers: 0, db_changes: 0, db_busy: 0 });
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

pub fn run() {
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
            let remote = Arc::new(Remote::new(Arc::new(FileStorage::new(&config_dir)), Box::new(KeyringStore::new()), &computer_name()));
            let ssh = SshManager::new(&config_dir, awan_core::ssh_config::default_path(), Box::new(KeyringStore::new()));
            ssh.use_remote(remote.clone());
            let host = remote.clone();
            // A failure is shown where remote access is set up (`HostView::problem`).
            tauri::async_runtime::spawn_blocking(move || host.resume());
            app.manage(TerminalState {
                ssh: Arc::new(ssh),
                remote,
                local: Arc::default(),
                files: Arc::default(),
                db: Arc::new(DbConnections::new(&config_dir, Box::new(KeyringStore::new()))),
                dbs: Arc::default(),
                queries: Arc::new(DbQueries::new(&config_dir)),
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
            // The terminal window and file windows take their sessions along.
            WindowEvent::Destroyed if window.label() != "main" => {
                window.state::<TerminalState>().close_owned_by(window.label());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            startup_error,
            platform_info,
            list_drives,
            list_buckets,
            check_bucket,
            mirror_space,
            save_drive,
            delete_drive,
            mount_drive,
            unmount_drive,
            sync_drive,
            open_drive,
            commands::open_website,
            commands::open_server_setup,
            commands::remote_computers,
            commands::remote_pair,
            commands::remote_forget,
            commands::remote_web_ports,
            commands::remote_open_web,
            commands::remote_shared,
            commands::remote_save_shared,
            remote_host,
            remote_enable,
            remote_disable,
            remote_invite,
            remote_cancel_invite,
            remote_revoke,
            remote_share,
            get_autostart,
            set_autostart,
            quit_app,
            set_language,
            commands::list_hosts,
            commands::save_host,
            commands::delete_host,
            commands::forget_host_key,
            import_ssh_config,
            export_ssh_config,
            open_terminal,
            commands::ssh_open,
            local_open,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_close_all,
            open_files,
            commands::files_open,
            commands::files_list,
            commands::files_mkdir,
            commands::files_rename,
            commands::files_remove,
            commands::files_chmod,
            commands::files_transfer,
            commands::files_cancel,
            commands::files_close,
            commands::db_list,
            commands::db_save,
            commands::db_delete,
            commands::db_test,
            open_db,
            commands::db_open,
            commands::db_databases,
            commands::db_use,
            commands::db_tables,
            commands::db_structure,
            commands::db_rows,
            commands::db_insert,
            commands::db_update,
            commands::db_delete_rows,
            commands::db_query,
            commands::db_schemas,
            commands::db_database_options,
            commands::db_design,
            commands::db_source,
            commands::db_plan,
            commands::db_run_plan,
            commands::db_create_file,
            commands::db_stop,
            commands::db_tx,
            commands::db_columns,
            commands::db_queries,
            commands::db_query_save,
            commands::db_query_delete,
            commands::db_history_clear,
            commands::db_history_set,
            commands::db_objects,
            commands::db_object_source,
            commands::db_users,
            commands::db_grants,
            commands::db_insert_many,
            commands::db_update_many,
            commands::db_load_cell,
            commands::db_save_cell,
            commands::db_export,
            commands::db_csv_preview,
            commands::db_import_csv,
            commands::db_run_file,
            commands::db_dump,
            commands::db_job,
            commands::db_job_stop,
            commands::db_relations,
            commands::db_processes,
            commands::db_end_process,
            commands::db_commit,
            commands::db_rollback,
            commands::db_safe_mode,
            commands::db_close,
            local_home,
            local_list,
            local_mkdir,
            local_rename,
            local_remove,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Awan Drive");
}

/// What this computer is called, for the devices that connect to it.
fn computer_name() -> String {
    let name = if cfg!(windows) { std::env::var("COMPUTERNAME").ok() } else { std::fs::read_to_string("/etc/hostname").ok() };
    name.map(|name| name.trim().chars().take(40).collect()).filter(|name: &String| !name.is_empty()).unwrap_or_else(|| "Awan Drive".into())
}

// ---------- Commands ----------

/// Whether this computer lets paired devices in, and which.
#[tauri::command]
pub async fn remote_host(state: State<'_, TerminalState>) -> Result<HostView> {
    let remote = state.remote.clone();
    blocking(move || remote.host()).await
}

#[tauri::command]
pub async fn remote_enable(state: State<'_, TerminalState>, input: HostInput) -> Result<()> {
    let remote = state.remote.clone();
    blocking(move || remote.enable(input)).await
}

#[tauri::command]
pub async fn remote_disable(state: State<'_, TerminalState>) -> Result<()> {
    let remote = state.remote.clone();
    blocking(move || remote.disable()).await
}

/// A pairing code, as text and as a QR code.
#[derive(Serialize)]
pub struct PairingCode {
    code: String,
    svg: String,
}

#[tauri::command]
pub async fn remote_invite(state: State<'_, TerminalState>) -> Result<PairingCode> {
    let code = state.remote.invite()?;
    Ok(PairingCode { svg: awan_core::net::pairing::qr(&code)?, code })
}

#[tauri::command]
pub fn remote_cancel_invite(state: State<'_, TerminalState>) {
    state.remote.cancel_invite();
}

#[tauri::command]
pub async fn remote_revoke(state: State<'_, TerminalState>, key: String) -> Result<()> {
    let remote = state.remote.clone();
    blocking(move || remote.revoke(&key)).await
}

/// Let a paired device take copies of these connections, with their passwords and keys.
#[tauri::command]
pub async fn remote_share(app: State<'_, AppState>, state: State<'_, TerminalState>, key: String, selection: Selection) -> Result<Shared> {
    let core = app.core();
    let (remote, ssh, db) = (state.remote.clone(), state.ssh.clone(), state.db.clone());
    blocking(move || {
        let (parcel, skipped) = share::pack(&selection, &ssh, &db, |id| core.clone()?.share_drive(id));
        let count = parcel.hosts.len() + parcel.databases.len() + parcel.buckets.len();
        if count > 0 {
            remote.share(&key, parcel)?;
        }
        Ok(Shared { count, skipped })
    })
    .await
}

/// A query string value: everything but unreserved characters percent-encoded.
fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Why the app could not start its core, if it could not.
#[tauri::command]
pub fn startup_error(state: State<'_, AppState>) -> Option<AppError> {
    state.0.as_ref().err().cloned()
}

#[tauri::command]
pub async fn platform_info() -> Result<PlatformInfo> {
    blocking(|| Ok(awan_core::platform::info())).await
}

#[tauri::command]
pub async fn list_drives(state: State<'_, AppState>) -> Result<Vec<DriveView>> {
    let core = state.core()?;
    blocking(move || core.drives()).await
}

#[tauri::command]
pub async fn list_buckets(
    state: State<'_, AppState>,
    connection: Connection,
    secret: Option<String>,
    drive_id: Option<String>,
) -> Result<Vec<String>> {
    let core = state.core()?;
    blocking(move || core.list_buckets(&connection, secret.as_deref(), drive_id.as_deref())).await
}

#[tauri::command]
pub async fn check_bucket(
    state: State<'_, AppState>,
    connection: Connection,
    secret: Option<String>,
    drive_id: Option<String>,
    bucket: String,
    prefix: String,
) -> Result<()> {
    let core = state.core()?;
    blocking(move || core.check_bucket(&connection, secret.as_deref(), drive_id.as_deref(), &bucket, &prefix)).await
}

/// Whether this computer can hold a mirror copy of the bucket in `folder` (sizes the bucket,
/// which takes a while on large ones).
#[tauri::command]
pub async fn mirror_space(
    state: State<'_, AppState>,
    connection: Connection,
    secret: Option<String>,
    drive_id: Option<String>,
    bucket: String,
    prefix: String,
    folder: String,
) -> Result<MirrorSpace> {
    let core = state.core()?;
    blocking(move || core.mirror_space(&connection, secret.as_deref(), drive_id.as_deref(), &bucket, &prefix, &folder)).await
}

#[tauri::command]
pub async fn save_drive(state: State<'_, AppState>, input: DriveInput) -> Result<Drive> {
    let core = state.core()?;
    blocking(move || core.save_drive(input)).await
}

#[tauri::command]
pub async fn delete_drive(state: State<'_, AppState>, id: String) -> Result<()> {
    let core = state.core()?;
    blocking(move || core.delete_drive(&id)).await
}

#[tauri::command]
pub async fn mount_drive(state: State<'_, AppState>, id: String) -> Result<()> {
    let core = state.core()?;
    blocking(move || core.mount(&id)).await
}

#[tauri::command]
pub async fn unmount_drive(state: State<'_, AppState>, id: String, force: bool) -> Result<()> {
    let core = state.core()?;
    blocking(move || core.unmount(&id, force)).await
}

/// Sync a mirror drive now, instead of waiting for the next check.
#[tauri::command]
pub async fn sync_drive(state: State<'_, AppState>, id: String) -> Result<()> {
    let core = state.core()?;
    blocking(move || core.sync_now(&id)).await
}

/// Open a drive in the file manager: a mounted stream drive, or a mirror drive's folder.
#[tauri::command]
pub async fn open_drive(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let path = state.core()?.open_path(&id)?;
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|err| AppError::new("open_failed", err.to_string()))
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool> {
    app.autolaunch().is_enabled().map_err(|err| AppError::new("autostart", err.to_string()))
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<()> {
    // The autostart entry records the path of the running binary. A debug build loads its
    // page from the Vite dev server, which is not running at login, so the window would
    // open on "Could not connect to 127.0.0.1". Only an installed build may register itself.
    if enabled && cfg!(debug_assertions) {
        return Err(AppError::new(
            "autostart",
            "Start at login can only be turned on from an installed build, not a development build.",
        ));
    }
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|err| AppError::new("autostart", err.to_string()))
}

/// Quit from the window. `force` skips the checks for pending uploads and open files.
#[tauri::command]
pub fn quit_app(app: AppHandle, force: bool) {
    quit(&app, force);
}

/// The window's language changed (or it just loaded): relabel the tray menu to match.
#[tauri::command]
pub fn set_language(app: AppHandle, lang: String) -> Result<()> {
    if let Some(items) = app.try_state::<TrayItems>() {
        items.set_language(&lang).map_err(|e| AppError::new("internal", e.to_string()))?;
    }
    Ok(())
}

/// Add the hosts of an ssh config file to `~/.ssh/config`.
#[tauri::command]
pub async fn import_ssh_config(state: State<'_, TerminalState>, path: String) -> Result<ImportSummary> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.import_config(std::path::Path::new(&path))).await
}

/// Write every host to a file in ssh config format; returns how many.
#[tauri::command]
pub async fn export_ssh_config(state: State<'_, TerminalState>, path: String) -> Result<usize> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.export_config(std::path::Path::new(&path))).await
}

/// What the terminal window should open a tab for: a host's SSH session, or (no host) a shell
/// on this computer.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenTab {
    host_id: Option<String>,
}

/// Open a tab in the terminal window, creating the window first if it is not there.
#[tauri::command]
pub async fn open_terminal(app: AppHandle, state: State<'_, TerminalState>, host_id: Option<String>) -> Result<()> {
    if let Some(id) = &host_id {
        let ssh = state.ssh.clone();
        let id = id.clone();
        blocking(move || ssh.host(&id).map(|_| ())).await?;
    }
    if let Some(window) = app.get_webview_window(TERMINAL_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return app
            .emit_to(TERMINAL_WINDOW, "terminal-open", OpenTab { host_id })
            .map_err(|err| AppError::new("window_failed", err.to_string()));
    }
    let query = match &host_id {
        Some(id) => format!("host={}", percent_encode(id)),
        None => "local=1".to_string(),
    };
    let url = WebviewUrl::App(format!("terminal.html?{query}").into());
    WebviewWindowBuilder::new(&app, TERMINAL_WINDOW, url)
        .title("Terminal — Awan Drive")
        .inner_size(1000.0, 640.0)
        .min_inner_size(480.0, 300.0)
        .build()
        .map_err(|err| AppError::new("window_failed", err.to_string()))?;
    Ok(())
}

/// Start a shell on this computer; output and its end arrive on `events`. Returns the session id.
#[tauri::command]
pub fn local_open(
    window: WebviewWindow,
    state: State<'_, TerminalState>,
    cols: u16,
    rows: u16,
    events: Channel<TermEvent>,
) -> Result<String> {
    let sink: TermSink = Box::new(move |event| {
        let _ = events.send(event);
    });
    state.local.open(window.label(), cols, rows, sink)
}

/// Open a file window for a host: its files next to this computer's.
#[tauri::command]
pub async fn open_files(app: AppHandle, state: State<'_, TerminalState>, host_id: String) -> Result<()> {
    let ssh = state.ssh.clone();
    let id = host_id.clone();
    let host = blocking(move || ssh.host(&id)).await?;
    let label = format!("{FILES_WINDOW_PREFIX}{}", awan_core::random_hex(6));
    let url = WebviewUrl::App(format!("files.html?host={}", percent_encode(&host_id)).into());
    WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{} — Awan Drive", host.name))
        .inner_size(1100.0, 680.0)
        .min_inner_size(640.0, 400.0)
        // Files are dragged between the panes inside the page; the webview's own handling of
        // dropped files would swallow those drags (on Windows).
        .disable_drag_drop_handler()
        .build()
        .map_err(|err| AppError::new("window_failed", err.to_string()))?;
    Ok(())
}

/// Open a database window for a saved connection.
#[tauri::command]
pub async fn open_db(app: AppHandle, state: State<'_, TerminalState>, id: String) -> Result<()> {
    let db = state.db.clone();
    let lookup = id.clone();
    let connection = blocking(move || db.get(&lookup)).await?;
    let label = format!("{DB_WINDOW_PREFIX}{}", awan_core::random_hex(6));
    let url = WebviewUrl::App(format!("db.html?id={}", percent_encode(&id)).into());
    WebviewWindowBuilder::new(&app, label, url)
        .title(format!("{} — Awan Drive", connection.name))
        .inner_size(1200.0, 760.0)
        .min_inner_size(720.0, 440.0)
        .build()
        .map_err(|err| AppError::new("window_failed", err.to_string()))?;
    Ok(())
}

#[tauri::command]
pub fn local_home() -> Result<String> {
    awan_core::files::local_home()
}

#[tauri::command]
pub async fn local_list(path: String) -> Result<Listing> {
    blocking(move || awan_core::files::local_list(&path)).await
}

#[tauri::command]
pub async fn local_mkdir(dir: String, name: String) -> Result<()> {
    blocking(move || awan_core::files::local_mkdir(&dir, &name)).await
}

#[tauri::command]
pub async fn local_rename(path: String, name: String) -> Result<()> {
    blocking(move || awan_core::files::local_rename(&path, &name)).await
}

#[tauri::command]
pub async fn local_remove(paths: Vec<String>) -> Result<()> {
    blocking(move || awan_core::files::local_remove(&paths)).await
}
