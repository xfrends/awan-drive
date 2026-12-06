//! Commands the window calls. Each one hands the work to the core on a blocking thread, so
//! the interface stays responsive while rclone is busy.

use crate::{AppState, TerminalState, TrayItems, TERMINAL_WINDOW};
use awan_core::config::{Connection, Drive};
use awan_core::error::{AppError, Result};
use awan_core::platform::PlatformInfo;
use awan_core::mirror::MirrorSpace;
use awan_core::ssh::{ImportSummary, SshHost, SshHostInput};
use awan_core::terminal::{is_local, TermEvent, TermSink};
use serde::Serialize;
use awan_core::{DriveInput, DriveView};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| AppError::new("internal", err.to_string()))?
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

/// Open the author's site (the footer credit) in the system browser.
#[tauri::command]
pub fn open_website(app: AppHandle) -> Result<()> {
    app.opener()
        .open_url("https://frendi.web.id", None::<&str>)
        .map_err(|err| AppError::new("browser_failed", err.to_string()))
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool> {
    app.autolaunch().is_enabled().map_err(|err| AppError::new("autostart", err.to_string()))
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<()> {
    let launcher = app.autolaunch();
    let result = if enabled { launcher.enable() } else { launcher.disable() };
    result.map_err(|err| AppError::new("autostart", err.to_string()))
}

/// Quit from the window. `force` skips the checks for pending uploads and open files.
#[tauri::command]
pub fn quit_app(app: AppHandle, force: bool) {
    crate::quit(&app, force);
}

// ---------- SSH ----------

/// The window's language changed (or it just loaded): relabel the tray menu to match.
#[tauri::command]
pub fn set_language(app: AppHandle, lang: String) -> Result<()> {
    if let Some(items) = app.try_state::<TrayItems>() {
        items.set_language(&lang).map_err(|e| AppError::new("internal", e.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn list_hosts(state: State<'_, TerminalState>) -> Result<Vec<SshHost>> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.hosts()).await
}

#[tauri::command]
pub async fn save_host(state: State<'_, TerminalState>, input: SshHostInput) -> Result<SshHost> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.save_host(input)).await
}

#[tauri::command]
pub async fn delete_host(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.delete_host(&id)).await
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

/// Stop trusting the server key known for a host (after the server was reinstalled).
#[tauri::command]
pub async fn forget_host_key(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.forget_host_key(&id)).await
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

/// Log in to a host and start a shell; output and the end of the session arrive on `events`.
/// Returns the session id.
#[tauri::command]
pub async fn ssh_open(
    window: WebviewWindow,
    state: State<'_, TerminalState>,
    host_id: String,
    cols: u32,
    rows: u32,
    trust_new: bool,
    events: Channel<TermEvent>,
) -> Result<String> {
    let sink: TermSink = Box::new(move |event| {
        let _ = events.send(event);
    });
    state.ssh.open(&host_id, window.label(), cols, rows, trust_new, sink).await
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

#[tauri::command]
pub fn term_write(state: State<'_, TerminalState>, session_id: String, data: String) -> Result<()> {
    if is_local(&session_id) {
        state.local.write(&session_id, data.as_bytes())
    } else {
        state.ssh.write(&session_id, data.into_bytes())
    }
}

#[tauri::command]
pub fn term_resize(state: State<'_, TerminalState>, session_id: String, cols: u16, rows: u16) -> Result<()> {
    if is_local(&session_id) {
        state.local.resize(&session_id, cols, rows)
    } else {
        state.ssh.resize(&session_id, cols.into(), rows.into())
    }
}

#[tauri::command]
pub fn term_close(state: State<'_, TerminalState>, session_id: String) {
    if is_local(&session_id) {
        state.local.close(&session_id);
    } else {
        state.ssh.close(&session_id);
    }
}

/// End every terminal session (the user agreed to quit while some were open).
#[tauri::command]
pub fn term_close_all(state: State<'_, TerminalState>) {
    state.close_all();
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
