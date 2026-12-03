//! Commands the window calls. Each one hands the work to the core on a blocking thread, so
//! the interface stays responsive while rclone is busy.

use crate::AppState;
use awan_core::config::{Connection, Drive};
use awan_core::error::{AppError, Result};
use awan_core::platform::PlatformInfo;
use awan_core::{DriveInput, DriveView};
use tauri::{AppHandle, State};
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

/// Open a mounted drive in the file manager.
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
